use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    extract::{ConnectInfo, Path, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use crate::{config, validate};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::net::SocketAddr;
use tower_sessions::Session;
use uuid::Uuid;

// request structure we get from the frontend
#[derive(Deserialize)]
pub struct SignupRequest {
    pub email: String,
    pub password: String,
    pub username: String,
    pub display_name: String,
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Serialize)]
struct ResendEmailRequest {
    from: String,
    to: Vec<String>,
    subject: String,
    html: String,
}

async fn send_email(to: &str, subject: &str, html_body: &str) -> Result<(), String> {
    let api_key =
        std::env::var("RESEND_API_KEY").map_err(|_| "RESEND_API_KEY not set".to_string())?;
    // Optionally allow configuring the FROM address, default to team@joinpraxis.me
    let from_email =
        std::env::var("MAIL_FROM").unwrap_or_else(|_| "team@joinpraxis.me".to_string());

    let client = reqwest::Client::new();
    let body = ResendEmailRequest {
        from: from_email,
        to: vec![to.to_string()],
        subject: subject.to_string(),
        html: html_body.to_string(),
    };

    let res = client
        .post("https://api.resend.com/emails")
        .bearer_auth(api_key)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Failed to send email request: {}", e))?;

    if !res.status().is_success() {
        let text = res
            .text()
            .await
            .unwrap_or_else(|_| "Unknown error".to_string());
        return Err(format!("Resend API error: {}", text));
    }

    Ok(())
}

/*
* Function: signup
* Description: takes SignupRequest and stores in DB
* Inputs:
* Gets .with_state from main.rs
* parses request and stores in payload
*
* Returns:
* success: Ok(impl IntoResponse
* OR an error tuple: Err((StatusCode, String))
*/
pub async fn signup(
    State(pool): State<PgPool>,
    session: Session,
    headers: axum::http::HeaderMap,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(payload): Json<SignupRequest>,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    let bad_request = |e| (StatusCode::BAD_REQUEST, e);
    let email = validate::email(&payload.email).map_err(bad_request)?;
    validate::password(&payload.password).map_err(bad_request)?;

    // check if email already exists
    let email_exists = sqlx::query!(
        "SELECT user_id FROM local_auths WHERE LOWER(email) = $1",
        email
    )
    .fetch_optional(&pool) // returns Some(row) if found, None if not
    .await
    // convert crashes/errors into an HTTP 500 error string
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // is_some(): if row found, email is taken and return HTTP 409 conflict error
    if email_exists.is_some() {
        return Err((StatusCode::CONFLICT, "Email already exists".to_string()));
    }

    // Sanitize inputs
    // We do NOT use ammonia::clean here because it HTML-encodes entities (e.g. & -> &amp;),
    // which leads to double encoding issues. React keeps us safe.
    let safe_username = payload.username.trim().to_lowercase();
    let safe_display_name = payload.display_name.trim();

    validate::username(&safe_username).map_err(bad_request)?;
    if safe_display_name.is_empty() {
        return Err(bad_request("Display name is required".to_string()));
    }

    // check if username already exists
    let username_exists = sqlx::query!("SELECT id FROM users WHERE username = $1", safe_username)
        .fetch_optional(&pool)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if username_exists.is_some() {
        return Err((
            StatusCode::CONFLICT,
            "That username is already taken".to_string(),
        ));
    }

    // create random salt string
    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();
    let password_hash = argon2
        // combine password + salt and run math
        .hash_password(payload.password.as_bytes(), &salt)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        // convert to string to save in DB
        .to_string();

    // Generate Verification Token
    let verification_token = Uuid::new_v4().to_string();

    // start SQL transaction to insert `users` and `local_auths` tables
    // Transaction ensures everything or nothing is executed
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Create User
    let user_id = sqlx::query!(
        // `RETURNING id` is a Postgres feature that returns the UUID it just generated
        "INSERT INTO users (username, display_name) VALUES ($1, $2) RETURNING id",
        safe_username,
        safe_display_name
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .id;

    // Create Local Auth
    sqlx::query!(
        "INSERT INTO local_auths (user_id, email, password_hash, verification_token) VALUES ($1, $2, $3, $4)",
        user_id,
        email,
        password_hash,
        verification_token
    )
    .execute(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    tx.commit()
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Send Verification Email via Resend
    let frontend_url = config::frontend_url();

    let verify_link = format!("{}/verify-email?token={}", frontend_url, verification_token);
    let email_body = format!(
        r#"
        <div style="font-family: sans-serif; max-width: 600px; margin: 0 auto;">
            <h2>Welcome to Praxis!</h2>
            <p>Please verify your email address by clicking the button below:</p>
            <a href="{}" style="display: inline-block; background-color: #000; color: #fff; padding: 10px 20px; text-decoration: none; border-radius: 5px; margin: 20px 0;">Verify Email</a>
            <p>Or copy and paste this link into your browser:</p>
            <p><a href="{}">{}</a></p>
        </div>
        "#,
        verify_link, verify_link, verify_link
    );

    // We spawn this so it doesn't block the response, or we can await it if we want to ensure it sent.
    // Awaiting is safer for now to report errors, but might slow down signup.
    // Logging error if it fails but not failing the signup is a good middle ground.
    if let Err(e) = send_email(&email, "Verify your email", &email_body).await {
        tracing::error!(
            "Failed to send verification email to {}: {}",
            email,
            e
        );
        // Note: User is created but email failed. They can use "Resend Verification" later.
    }

    // Log the user in
    crate::session::log_in(&pool, &session, user_id, &headers, addr).await?;

    tracing::info!("Signup successful for user_id: {}", user_id);

    Ok((
        StatusCode::CREATED,
        "User created successfully. Please verify your email.".to_string(),
    ))
}

#[derive(Deserialize)]
pub struct VerifyEmailRequest {
    pub token: String,
}

pub async fn verify_email(
    State(pool): State<PgPool>,
    Json(payload): Json<VerifyEmailRequest>,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    let result = sqlx::query!(
        "UPDATE local_auths SET verified = TRUE, verification_token = NULL WHERE verification_token = $1 RETURNING user_id",
        payload.token
    )
    .fetch_optional(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    match result {
        Some(_) => Ok((StatusCode::OK, "Email verified successfully".to_string())),
        None => Err((
            StatusCode::BAD_REQUEST,
            "Invalid or expired verification token".to_string(),
        )),
    }
}

#[derive(Deserialize)]
pub struct ResendVerificationRequest {
    pub email: String,
}

pub async fn resend_verification(
    State(pool): State<PgPool>,
    Json(payload): Json<ResendVerificationRequest>,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    // Check if user exists and is not verified
    let row = sqlx::query!(
        r#"SELECT user_id, email, verified FROM local_auths
           WHERE LOWER(email) = LOWER($1) ORDER BY (email = $1) DESC LIMIT 1"#,
        payload.email.trim()
    )
    .fetch_optional(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if let Some(record) = row {
        if record.verified.unwrap_or(false) {
            return Err((
                StatusCode::BAD_REQUEST,
                "Email already verified".to_string(),
            ));
        }

        // Generate new token
        let verification_token = Uuid::new_v4().to_string();

        // Update DB
        sqlx::query!(
            "UPDATE local_auths SET verification_token = $1 WHERE user_id = $2",
            verification_token,
            record.user_id
        )
        .execute(&pool)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        // Send Email via Resend
        let frontend_url = config::frontend_url();

        let verify_link = format!("{}/verify-email?token={}", frontend_url, verification_token);
        let email_body = format!(
            r#"
            <div style="font-family: sans-serif; max-width: 600px; margin: 0 auto;">
                <h2>Verify your email</h2>
                <p>You requested a new verification link. Click below to verify:</p>
                <a href="{}" style="display: inline-block; background-color: #000; color: #fff; padding: 10px 20px; text-decoration: none; border-radius: 5px; margin: 20px 0;">Verify Email</a>
            </div>
            "#,
            verify_link
        );

        if let Err(e) = send_email(&record.email, "Verify your email", &email_body).await {
            tracing::error!("Failed to resend verification email: {}", e);
            return Err((
                StatusCode::BAD_GATEWAY,
                "Failed to send email".to_string(),
            ));
        }

        Ok((StatusCode::OK, "Verification email sent".to_string()))
    } else {
        // Return OK even if email not found to prevent enumeration, or Bad Request?
        // For now, let's be honest for UX (or Bad Request if typical auth)
        // Better security practice: "If that email exists, we sent a link."
        Ok((
            StatusCode::OK,
            "If that email exists, we sent a verification link.".to_string(),
        ))
    }
}
pub async fn login(
    State(pool): State<PgPool>,
    session: Session,
    headers: axum::http::HeaderMap,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(payload): Json<LoginRequest>,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    // find user by email
    let user = sqlx::query!(
        r#"SELECT user_id, password_hash FROM local_auths
           WHERE LOWER(email) = LOWER($1) ORDER BY (email = $1) DESC LIMIT 1"#,
        payload.email.trim()
    )
    .fetch_optional(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // if user not found, return error
    let user = match user {
        Some(u) => u,
        None => {
            return Err((
                StatusCode::UNAUTHORIZED,
                "Invalid email or password".to_string(),
            ));
        }
    };

    // parse hash from DB
    let parsed_hash = match PasswordHash::new(&user.password_hash) {
        Ok(hash) => hash,
        Err(e) => {
            tracing::error!("Corrupted password hash for user {}: {}", user.user_id, e);
            return Err((
                StatusCode::UNAUTHORIZED,
                "Invalid email or password".to_string(),
            ));
        }
    };

    // verify password
    Argon2::default()
        .verify_password(payload.password.as_bytes(), &parsed_hash)
        .map_err(|e| {
            tracing::warn!("Failed login attempt for user {}: {}", user.user_id, e);
            (
                StatusCode::UNAUTHORIZED,
                "Invalid email or password".to_string(),
            )
        })?;

    // Check if user has 2FA enabled
    let has_2fa = crate::totp::has_2fa_enabled(&pool, user.user_id).await?;

    if has_2fa {
        // Store pending 2FA verification in session
        session
            .insert("pending_2fa_user_id", user.user_id)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        tracing::info!("2FA required for user_id: {}", user.user_id);

        return Ok(Json(serde_json::json!({
            "requires_2fa": true,
            "message": "2FA verification required"
        })));
    }
    // No 2FA - complete login directly
    crate::session::log_in(&pool, &session, user.user_id, &headers, addr).await?;

    tracing::info!("Login successful for user_id: {}", user.user_id);

    // return success
    Ok(Json(serde_json::json!({
        "success": true,
        "message": "Login successful"
    })))
}

pub async fn logout(State(pool): State<PgPool>, session: Session) -> impl IntoResponse {
    if let Some(id) = session.id() {
        let _ = crate::session::forget_session(&pool, &id.to_string()).await;
    }
    let _ = session.delete().await;
    Ok::<_, (StatusCode, String)>((StatusCode::OK, "Logged out successfully".to_string()))
}

#[derive(Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

pub async fn change_password(
    State(pool): State<PgPool>,
    session: Session,
    Json(payload): Json<ChangePasswordRequest>,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    // Get user_id from session
    let user_id: Uuid = session
        .get("user_id")
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::UNAUTHORIZED, "Not logged in".to_string()))?;

    // Get current password hash
    let user = sqlx::query!(
        "SELECT password_hash FROM local_auths WHERE user_id = $1",
        user_id
    )
    .fetch_optional(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((StatusCode::NOT_FOUND, "User not found".to_string()))?;

    // Verify current password
    let parsed_hash = PasswordHash::new(&user.password_hash).map_err(|e| {
        tracing::error!("Corrupted password hash for user {}: {}", user_id, e);
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Password verification failed".to_string(),
        )
    })?;

    Argon2::default()
        .verify_password(payload.current_password.as_bytes(), &parsed_hash)
        .map_err(|_| {
            (
                StatusCode::UNAUTHORIZED,
                "Current password is incorrect".to_string(),
            )
        })?;

    validate::password(&payload.new_password).map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    // Check if new password is the same as current password
    if payload.new_password == payload.current_password {
        return Err((
            StatusCode::BAD_REQUEST,
            "New password cannot be the same as current password".to_string(),
        ));
    }

    // Hash new password
    let salt = SaltString::generate(&mut OsRng);
    let new_password_hash = Argon2::default()
        .hash_password(payload.new_password.as_bytes(), &salt)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .to_string();

    // Update password in database
    sqlx::query!(
        "UPDATE local_auths SET password_hash = $1 WHERE user_id = $2",
        new_password_hash,
        user_id
    )
    .execute(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Anyone who got in with the old password should be kicked out
    let current = session.id().map(|id| id.to_string());
    crate::session::revoke_sessions(&pool, user_id, current).await?;

    tracing::info!("Password changed for user_id: {}", user_id);

    Ok((StatusCode::OK, "Password changed successfully".to_string()))
}

#[derive(Deserialize)]
pub struct ForgotPasswordRequest {
    pub email: String,
}

pub async fn forgot_password(
    State(pool): State<PgPool>,
    Json(payload): Json<ForgotPasswordRequest>,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    // Check if user exists
    let user = sqlx::query!(
        r#"SELECT user_id, email FROM local_auths
           WHERE LOWER(email) = LOWER($1) ORDER BY (email = $1) DESC LIMIT 1"#,
        payload.email.trim()
    )
    .fetch_optional(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if let Some(u) = user {
        // Generate reset token and expiry (1 hour)
        let reset_token = Uuid::new_v4().to_string();
        let expires_at = chrono::Utc::now() + chrono::Duration::hours(1);

        sqlx::query!(
            "UPDATE local_auths SET password_reset_token = $1, password_reset_expires_at = $2 WHERE user_id = $3",
            reset_token,
            expires_at,
            u.user_id
        )
        .execute(&pool)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        // Send Email
        let frontend_url = config::frontend_url();

        let reset_link = format!("{}/reset-password?token={}", frontend_url, reset_token);
        let email_body = format!(
            r#"
            <div style="font-family: sans-serif; max-width: 600px; margin: 0 auto;">
                <h2>Reset Your Password</h2>
                <p>We received a request to reset your password. Click the link below to verify it's you:</p>
                <a href="{}" style="display: inline-block; background-color: #000; color: #fff; padding: 10px 20px; text-decoration: none; border-radius: 5px; margin: 20px 0;">Reset Password</a>
                <p>If you didn't request this, you can safely ignore this email.</p>
                <p>Link expires in 1 hour.</p>
            </div>
            "#,
            reset_link
        );

        if let Err(e) = send_email(&u.email, "Reset your password", &email_body).await {
            tracing::error!("Failed to send reset password email: {}", e);
            return Err((
                StatusCode::BAD_GATEWAY,
                "Failed to send email".to_string(),
            ));
        }
    }

    // Always return OK to prevent email enumeration
    Ok((
        StatusCode::OK,
        "If an account exists with that email, a reset link has been sent.".to_string(),
    ))
}

#[derive(Deserialize)]
pub struct ResetPasswordRequest {
    pub token: String,
    pub new_password: String,
}

pub async fn reset_password(
    State(pool): State<PgPool>,
    Json(payload): Json<ResetPasswordRequest>,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    // Find user by token and check expiry
    let record = sqlx::query!(
        "SELECT user_id, password_reset_expires_at FROM local_auths WHERE password_reset_token = $1",
        payload.token
    )
    .fetch_optional(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let record = match record {
        Some(r) => r,
        None => {
            return Err((
                StatusCode::BAD_REQUEST,
                "Invalid or expired reset token".to_string(),
            ))
        }
    };

    if let Some(expires_at) = record.password_reset_expires_at {
        if chrono::Utc::now() > expires_at {
            return Err((
                StatusCode::BAD_REQUEST,
                "Reset token has expired".to_string(),
            ));
        }
    } else {
        // Should not happen if token exists, but fail safe
        return Err((StatusCode::BAD_REQUEST, "Invalid token state".to_string()));
    }

    validate::password(&payload.new_password).map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    // Hash new password
    let salt = SaltString::generate(&mut OsRng);
    let password_hash = Argon2::default()
        .hash_password(payload.new_password.as_bytes(), &salt)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .to_string();

    // Update password and clear token. Opening the emailed link also proves the
    // address is theirs, so mark it verified.
    // Using a transaction to be safe
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    sqlx::query!(
        "UPDATE local_auths SET password_hash = $1, password_reset_token = NULL, password_reset_expires_at = NULL, verified = TRUE, verification_token = NULL WHERE user_id = $2",
        password_hash,
        record.user_id
    )
    .execute(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    tx.commit()
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    crate::session::revoke_sessions(&pool, record.user_id, None).await?;

    Ok((
        StatusCode::OK,
        "Password has been reset successfully. You can now login.".to_string(),
    ))
}

#[derive(Deserialize)]
pub struct SetPasswordRequest {
    pub email: String,
    pub new_password: String,
}

/// Set password for OAuth-only users (creates local_auth record)
pub async fn set_password(
    State(pool): State<PgPool>,
    session: Session,
    Json(payload): Json<SetPasswordRequest>,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    // Get user_id from session
    let user_id: Uuid = session
        .get("user_id")
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::UNAUTHORIZED, "Not logged in".to_string()))?;

    // Check if user already has a password
    let existing = sqlx::query!(
        "SELECT user_id FROM local_auths WHERE user_id = $1",
        user_id
    )
    .fetch_optional(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if existing.is_some() {
        return Err((
            StatusCode::BAD_REQUEST,
            "Password already set. Use change-password instead.".to_string(),
        ));
    }

    let email = validate::email(&payload.email).map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    // Check email isn't already used
    let email_exists = sqlx::query!(
        "SELECT user_id FROM local_auths WHERE LOWER(email) = $1",
        email
    )
    .fetch_optional(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if email_exists.is_some() {
        return Err((StatusCode::BAD_REQUEST, "Email already in use".to_string()));
    }

    validate::password(&payload.new_password).map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    // Hash new password
    let salt = SaltString::generate(&mut OsRng);
    let password_hash = Argon2::default()
        .hash_password(payload.new_password.as_bytes(), &salt)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .to_string();

    // Create local_auth record
    sqlx::query!(
        "INSERT INTO local_auths (user_id, email, password_hash) VALUES ($1, $2, $3)",
        user_id,
        email,
        password_hash
    )
    .execute(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    tracing::info!("Password set for OAuth user_id: {}", user_id);

    Ok((StatusCode::OK, "Password set successfully".to_string()))
}

// --- Linked Accounts ---

#[derive(Serialize)]
pub struct LinkedAccount {
    pub provider: String,
    pub provider_email: Option<String>,
}

pub async fn list_linked_accounts(
    State(pool): State<PgPool>,
    session: Session,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    let user_id: Uuid = session
        .get("user_id")
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::UNAUTHORIZED, "Not logged in".to_string()))?;

    let accounts = sqlx::query!(
        "SELECT provider, provider_email FROM oauth_connections WHERE user_id = $1",
        user_id
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let result: Vec<LinkedAccount> = accounts
        .into_iter()
        .map(|a| LinkedAccount {
            provider: a.provider,
            provider_email: a.provider_email,
        })
        .collect();

    Ok(Json(result))
}

pub async fn unlink_account(
    State(pool): State<PgPool>,
    session: Session,
    Path(provider): Path<String>,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    let user_id: Uuid = session
        .get("user_id")
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::UNAUTHORIZED, "Not logged in".to_string()))?;

    // Safety check: user must have another auth method
    let has_password = sqlx::query!(
        "SELECT user_id FROM local_auths WHERE user_id = $1",
        user_id
    )
    .fetch_optional(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .is_some();

    let other_oauth_count = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM oauth_connections WHERE user_id = $1 AND provider != $2",
        user_id,
        provider
    )
    .fetch_one(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .unwrap_or(0);

    let passkey_count = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM passkey_credentials WHERE user_id = $1",
        user_id
    )
    .fetch_one(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .unwrap_or(0);

    if !has_password && other_oauth_count == 0 && passkey_count == 0 {
        return Err((
            StatusCode::BAD_REQUEST,
            "Cannot unlink your only sign-in method. Add a password or link another account first."
                .to_string(),
        ));
    }

    let result = sqlx::query!(
        "DELETE FROM oauth_connections WHERE user_id = $1 AND provider = $2",
        user_id,
        provider
    )
    .execute(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if result.rows_affected() == 0 {
        return Err((StatusCode::NOT_FOUND, "Account not linked".to_string()));
    }

    tracing::info!("User {} unlinked {} account", user_id, provider);

    Ok((
        StatusCode::OK,
        format!("{} account unlinked successfully", provider),
    ))
}
