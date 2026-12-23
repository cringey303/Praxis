//! Google and GitHub sign-in, and linking those accounts from settings.
use crate::{config, validate};
use axum::{
    extract::{ConnectInfo, Query, State},
    http::{HeaderMap, StatusCode},
    response::Redirect,
};
use oauth2::{
    basic::BasicClient, reqwest::async_http_client, AuthUrl, AuthorizationCode, ClientId,
    ClientSecret, CsrfToken, RedirectUrl, Scope, TokenResponse, TokenUrl,
};
use serde::{de::DeserializeOwned, Deserialize};
use sqlx::PgPool;
use std::net::SocketAddr;
use tower_sessions::Session;
use uuid::Uuid;

type ApiError = (StatusCode, String);

fn internal(e: impl ToString) -> ApiError {
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

#[derive(Clone, Copy)]
enum Provider {
    Google,
    Github,
}

impl Provider {
    fn name(self) -> &'static str {
        match self {
            Provider::Google => "google",
            Provider::Github => "github",
        }
    }

    fn state_key(self) -> String {
        format!("oauth_state_{}", self.name())
    }

    fn client(self) -> Result<BasicClient, ApiError> {
        let (auth_url, token_url) = match self {
            Provider::Google => (
                "https://accounts.google.com/o/oauth2/v2/auth",
                "https://oauth2.googleapis.com/token",
            ),
            Provider::Github => (
                "https://github.com/login/oauth/authorize",
                "https://github.com/login/oauth/access_token",
            ),
        };
        let var = |suffix: &str| {
            let key = format!("{}_{}", self.name().to_uppercase(), suffix);
            std::env::var(&key).map_err(|_| {
                tracing::error!("{} is not set", key);
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "This sign-in method is not configured".to_string(),
                )
            })
        };
        Ok(BasicClient::new(
            ClientId::new(var("CLIENT_ID")?),
            Some(ClientSecret::new(var("CLIENT_SECRET")?)),
            AuthUrl::new(auth_url.to_string()).map_err(internal)?,
            Some(TokenUrl::new(token_url.to_string()).map_err(internal)?),
        )
        .set_redirect_uri(RedirectUrl::new(var("REDIRECT_URL")?).map_err(internal)?))
    }
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    // Both are missing when the user cancels on the provider's page
    code: Option<String>,
    state: Option<String>,
}

/// What we need to know about someone, whichever provider they came from.
struct ExternalUser {
    id: String,
    /// Always an address the provider has verified
    email: String,
    username_hint: String,
    display_name: String,
}

pub async fn google_login(session: Session) -> Result<Redirect, ApiError> {
    start(Provider::Google, &["email", "profile"], session).await
}

pub async fn github_login(session: Session) -> Result<Redirect, ApiError> {
    start(Provider::Github, &["user:email"], session).await
}

async fn start(
    provider: Provider,
    scopes: &[&str],
    session: Session,
) -> Result<Redirect, ApiError> {
    let (auth_url, state) = provider
        .client()?
        .authorize_url(CsrfToken::new_random)
        .add_scopes(scopes.iter().map(|s| Scope::new(s.to_string())))
        .url();

    // Remembered so the callback can prove this browser started the flow
    session
        .insert(&provider.state_key(), state.secret())
        .await
        .map_err(internal)?;

    Ok(Redirect::to(auth_url.as_str()))
}

pub async fn google_callback(
    State(pool): State<PgPool>,
    session: Session,
    headers: HeaderMap,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Query(query): Query<CallbackQuery>,
) -> Result<Redirect, ApiError> {
    finish(Provider::Google, &pool, &session, &headers, addr, query).await
}

pub async fn github_callback(
    State(pool): State<PgPool>,
    session: Session,
    headers: HeaderMap,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Query(query): Query<CallbackQuery>,
) -> Result<Redirect, ApiError> {
    finish(Provider::Github, &pool, &session, &headers, addr, query).await
}

async fn finish(
    provider: Provider,
    pool: &PgPool,
    session: &Session,
    headers: &HeaderMap,
    addr: SocketAddr,
    query: CallbackQuery,
) -> Result<Redirect, ApiError> {
    // Already logged in means they are linking an account from settings
    let current_user: Option<Uuid> = session.get("user_id").await.map_err(internal)?;
    let frontend_url = config::frontend_url();
    let fail = |code: &str| {
        let page = if current_user.is_some() {
            "settings/security"
        } else {
            "login"
        };
        Ok(Redirect::to(&format!(
            "{}/{}?error={}",
            frontend_url, page, code
        )))
    };

    let expected_state: Option<String> = session
        .remove(&provider.state_key())
        .await
        .map_err(internal)?;
    let Some(code) = query.code else {
        return fail("oauth_cancelled");
    };
    if expected_state.is_none() || expected_state != query.state {
        return fail("oauth_expired");
    }

    let token = provider
        .client()?
        .exchange_code(AuthorizationCode::new(code))
        .request_async(async_http_client)
        .await
        .map_err(internal)?;
    let access_token = token.access_token().secret();

    let external = match provider {
        Provider::Google => fetch_google_user(access_token).await?,
        Provider::Github => fetch_github_user(access_token).await?,
    };
    let Some(external) = external else {
        return fail("oauth_no_email");
    };

    let linked_user = sqlx::query!(
        "SELECT user_id FROM oauth_connections WHERE provider = $1 AND provider_id = $2",
        provider.name(),
        external.id
    )
    .fetch_optional(pool)
    .await
    .map_err(internal)?
    .and_then(|row| row.user_id);

    let user_id = match (current_user, linked_user) {
        (Some(current), Some(linked)) if current != linked => return fail("already_linked"),
        (Some(current), _) => current,
        (None, Some(linked)) => linked,
        (None, None) => {
            let local = sqlx::query!(
                r#"SELECT user_id, verified FROM local_auths
                   WHERE LOWER(email) = LOWER($1) ORDER BY (email = $1) DESC LIMIT 1"#,
                external.email
            )
            .fetch_optional(pool)
            .await
            .map_err(internal)?;

            match local {
                Some(l) if l.verified.unwrap_or(false) => l.user_id,
                // Whoever made that account never proved they own the address. Signing
                // the real owner into it would share it with a stranger.
                Some(_) => return fail("email_unverified"),
                None => create_user(pool, &external).await?,
            }
        }
    };

    sqlx::query!(
        r#"INSERT INTO oauth_connections (user_id, provider, provider_id, access_token, provider_email)
           VALUES ($1, $2, $3, $4, $5)
           ON CONFLICT (provider, provider_id) DO UPDATE SET access_token = $4, provider_email = $5"#,
        user_id,
        provider.name(),
        external.id,
        access_token,
        external.email
    )
    .execute(pool)
    .await
    .map_err(internal)?;

    if current_user.is_some() {
        return Ok(Redirect::to(&format!("{}/settings/security", frontend_url)));
    }
    crate::session::log_in(pool, session, user_id, headers, addr).await?;
    Ok(Redirect::to(&format!("{}/dashboard", frontend_url)))
}

/// Create an account with the first free username based on the provider's hint.
async fn create_user(pool: &PgPool, external: &ExternalUser) -> Result<Uuid, ApiError> {
    let base = validate::username_base(&external.username_hint);
    for attempt in 0..20 {
        let username = match attempt {
            0 => base.clone(),
            1..=9 => format!("{}{}", base, attempt + 1),
            _ => format!("{}{}", base, rand::random::<u16>()),
        };
        if validate::username(&username).is_err() {
            continue; // reserved word
        }
        let created = sqlx::query_scalar!(
            r#"INSERT INTO users (username, display_name) VALUES ($1, $2)
               ON CONFLICT (username) DO NOTHING RETURNING id"#,
            username,
            external.display_name
        )
        .fetch_optional(pool)
        .await
        .map_err(internal)?;
        if let Some(id) = created {
            return Ok(id);
        }
    }
    Err(internal("Could not find a free username"))
}

async fn get_json<T: DeserializeOwned>(url: &str, access_token: &str) -> Result<T, ApiError> {
    reqwest::Client::new()
        .get(url)
        .header("User-Agent", "praxis-app")
        .bearer_auth(access_token)
        .send()
        .await
        .and_then(|res| res.error_for_status())
        .map_err(internal)?
        .json()
        .await
        .map_err(internal)
}

/// `None` when the account has no verified email.
async fn fetch_google_user(access_token: &str) -> Result<Option<ExternalUser>, ApiError> {
    #[derive(Deserialize)]
    struct GoogleUser {
        sub: String,
        email: String,
        #[serde(default)]
        email_verified: bool,
        name: Option<String>,
    }

    let user: GoogleUser = get_json(
        "https://www.googleapis.com/oauth2/v3/userinfo",
        access_token,
    )
    .await?;
    if !user.email_verified {
        return Ok(None);
    }

    let local_part = user.email.split('@').next().unwrap_or_default().to_string();
    Ok(Some(ExternalUser {
        id: user.sub,
        display_name: user.name.unwrap_or_else(|| local_part.clone()),
        username_hint: local_part,
        email: user.email,
    }))
}

/// `None` when the account has no verified email.
async fn fetch_github_user(access_token: &str) -> Result<Option<ExternalUser>, ApiError> {
    #[derive(Deserialize)]
    struct GithubUser {
        id: i64,
        name: Option<String>,
        login: String,
    }
    #[derive(Deserialize)]
    struct GithubEmail {
        email: String,
        primary: bool,
        verified: bool,
    }

    let user: GithubUser = get_json("https://api.github.com/user", access_token).await?;
    let emails: Vec<GithubEmail> =
        get_json("https://api.github.com/user/emails", access_token).await?;
    let Some(email) = emails.into_iter().find(|e| e.primary && e.verified) else {
        return Ok(None);
    };

    Ok(Some(ExternalUser {
        id: user.id.to_string(),
        email: email.email,
        display_name: user.name.unwrap_or_else(|| user.login.clone()),
        username_hint: user.login,
    }))
}
