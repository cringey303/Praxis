use axum::{
    http::StatusCode,
    response::{IntoResponse, Json},
};
use axum_extra::extract::Multipart;
use serde_json::json;
use tower_sessions::Session;
use uuid::Uuid;

use crate::r2::{create_r2_client, upload_to_r2};

/// Largest accepted request. The UI allows 10MB images; the rest is multipart overhead.
pub const MAX_UPLOAD_BYTES: usize = 11 * 1024 * 1024;

/// Raster formats only: SVGs can carry scripts and would be served from our bucket.
fn extension_for(content_type: &str) -> Option<&'static str> {
    match content_type {
        "image/jpeg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/avif" => Some("avif"),
        _ => None,
    }
}

pub async fn upload_image(
    session: Session,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    if !matches!(session.get::<Uuid>("user_id").await, Ok(Some(_))) {
        return Err((StatusCode::UNAUTHORIZED, "Not logged in".to_string()));
    }

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| (e.status(), e.body_text()))?
    {
        if field.name() != Some("file") {
            continue;
        }

        let content_type = field.content_type().unwrap_or("").to_string();
        let ext = extension_for(&content_type).ok_or((
            StatusCode::BAD_REQUEST,
            "Unsupported image type. Use JPG, PNG, GIF, WebP or AVIF.".to_string(),
        ))?;
        let data = field.bytes().await.map_err(|e| (e.status(), e.body_text()))?;

        let not_configured = |e| {
            tracing::error!("R2 is not configured: {}", e);
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Image uploads are not configured".to_string(),
            )
        };
        let client = create_r2_client().map_err(not_configured)?;
        let bucket = std::env::var("R2_BUCKET_NAME").map_err(not_configured)?;
        let public_url = std::env::var("R2_PUBLIC_URL").map_err(not_configured)?;

        let key = format!("{}.{}", Uuid::new_v4(), ext);
        upload_to_r2(&client, &bucket, &key, data.to_vec(), &content_type)
            .await
            .map_err(|e| {
                tracing::error!("Failed to upload to R2: {:?}", e);
                (StatusCode::BAD_GATEWAY, "Failed to upload file".to_string())
            })?;

        return Ok(Json(
            json!({ "url": format!("{}/{}", public_url.trim_end_matches('/'), key) }),
        ));
    }

    Err((StatusCode::BAD_REQUEST, "No file uploaded".to_string()))
}
