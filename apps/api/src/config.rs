//! Small helpers for reading deployment configuration from the environment.

/// Frontend origins, from the comma-separated `FRONTEND_URL`.
pub fn frontend_urls() -> Vec<String> {
    parse_urls(&std::env::var("FRONTEND_URL").unwrap_or_default())
}

/// The canonical frontend origin (first entry), used for redirects and email links.
pub fn frontend_url() -> String {
    frontend_urls().remove(0)
}

/// Whether cookies need the `Secure` flag. Derived from the frontend URL so it is
/// right on any host, not just one that sets a particular platform variable.
pub fn secure_cookies() -> bool {
    frontend_url().starts_with("https://")
}

/// Images must come from our own bucket (or the legacy uploads path). `next/image`
/// throws on unknown hosts, so one bad URL would break the feed for everybody.
pub fn is_own_image_url(url: &str) -> bool {
    let base = std::env::var("R2_PUBLIC_URL").unwrap_or_default();
    is_image_url_under(url, &base)
}

fn is_image_url_under(url: &str, base: &str) -> bool {
    let base = base.trim_end_matches('/');
    url.starts_with("/uploads/") || (!base.is_empty() && url.starts_with(&format!("{}/", base)))
}

fn parse_urls(raw: &str) -> Vec<String> {
    let urls: Vec<String> = raw
        .split(',')
        .map(|u| u.trim().trim_end_matches('/').to_string())
        .filter(|u| !u.is_empty())
        .collect();
    if urls.is_empty() {
        vec!["http://localhost:3000".to_string()]
    } else {
        urls
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_normalises_frontend_urls() {
        assert_eq!(
            parse_urls("https://a.com/, https://b.com"),
            ["https://a.com", "https://b.com"]
        );
        assert_eq!(parse_urls(""), ["http://localhost:3000"]);
    }

    #[test]
    fn only_accepts_own_images() {
        let base = "https://pub-1.r2.dev";
        assert!(is_image_url_under("https://pub-1.r2.dev/a.png", base));
        assert!(is_image_url_under("/uploads/a.png", base));
        assert!(!is_image_url_under("https://pub-1.r2.dev.evil.com/a.png", base));
        assert!(!is_image_url_under("https://evil.com/a.png", base));
        assert!(!is_image_url_under("https://evil.com/a.png", ""));
    }
}
