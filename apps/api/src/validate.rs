//! Input validation shared by signup, OAuth and profile editing.
use oauth2::url::Url;

pub const MIN_PASSWORD_LEN: usize = 6;
const MAX_USERNAME_LEN: usize = 20;

/// Usernames live at the site root (`/<username>`), so every top-level route is reserved.
const RESERVED_USERNAMES: &[&str] = &[
    "login",
    "signup",
    "dashboard",
    "settings",
    "api",
    "profile",
    "logout",
    "manifest.json",
    "manifest.webmanifest",
    "robots.txt",
    "sitemap.xml",
    "favicon.ico",
    "sw.js",
    "admin",
    "user",
    "static",
    "public",
    "assets",
    "uploads",
    "help",
    "about",
    "contact",
    "terms",
    "privacy",
    "announcements",
    "design-system",
    "forgot-password",
    "reset-password",
    "verify-email",
];

fn is_username_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-' | '.')
}

/// Expects an already lowercased username.
pub fn username(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > MAX_USERNAME_LEN {
        return Err(format!("Username must be 1-{} characters", MAX_USERNAME_LEN));
    }
    if !name.chars().all(is_username_char) || !name.starts_with(|c: char| c.is_ascii_alphanumeric())
    {
        return Err(
            "Username can only use letters, numbers, dots, dashes and underscores, and must start with a letter or number"
                .to_string(),
        );
    }
    if RESERVED_USERNAMES.contains(&name) {
        return Err("Username is reserved".to_string());
    }
    Ok(())
}

/// Turn an email local part or GitHub login into a usable base username.
/// Leaves room for a numeric suffix.
pub fn username_base(hint: &str) -> String {
    let base: String = hint
        .to_lowercase()
        .chars()
        .filter(|c| is_username_char(*c))
        .collect::<String>()
        .trim_start_matches(|c: char| !c.is_ascii_alphanumeric())
        .chars()
        .take(MAX_USERNAME_LEN - 5)
        .collect();
    if base.is_empty() {
        "member".to_string()
    } else {
        base
    }
}

pub fn password(password: &str) -> Result<(), String> {
    if password.len() < MIN_PASSWORD_LEN {
        return Err(format!(
            "Password must be at least {} characters",
            MIN_PASSWORD_LEN
        ));
    }
    Ok(())
}

/// Returns the normalised (trimmed, lowercased) email.
pub fn email(email: &str) -> Result<String, String> {
    let email = email.trim().to_lowercase();
    let valid = email.len() <= 254
        && !email.chars().any(char::is_whitespace)
        && matches!(email.split_once('@'), Some((local, domain))
            if !local.is_empty()
                && !domain.contains('@')
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.'));
    if valid {
        Ok(email)
    } else {
        Err("Please enter a valid email address".to_string())
    }
}

/// Checks the format only. Fetching the URL from the server would let users probe
/// our internal network, and made saving fail whenever someone's site was slow.
pub fn website(website: &str) -> Result<String, String> {
    let website = website.trim();
    if website.is_empty() {
        return Ok(String::new());
    }
    let full = if website.starts_with("http://") || website.starts_with("https://") {
        website.to_string()
    } else {
        format!("https://{}", website)
    };
    match Url::parse(&full) {
        Ok(url) if url.domain().is_some_and(|d| d.contains('.')) => Ok(website.to_string()),
        _ => Err("Please enter a valid website (e.g., example.com)".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames() {
        for ok in ["lucas", "a", "test_user_1234abcd", "j.doe-2"] {
            assert!(username(ok).is_ok(), "{ok}");
        }
        for bad in [
            "", "a/b", "has space", "Upper", ".dot", "admin", "announcements", "é",
            "waytoolongtobeausername",
        ] {
            assert!(username(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn username_bases_are_valid() {
        assert_eq!(username_base("John.Doe+spam"), "john.doespam");
        for hint in ["", "++", "_x", "averyveryverylongemailaddress"] {
            assert!(username(&username_base(hint)).is_ok(), "{hint}");
        }
    }

    #[test]
    fn emails() {
        assert_eq!(email(" Me@Example.COM ").unwrap(), "me@example.com");
        for bad in ["", "a", "a@b", "@b.com", "a b@c.com", "a@@b.com", "a@.com"] {
            assert!(email(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn websites() {
        for ok in ["", "example.com", "https://example.com/a?b=c"] {
            assert!(website(ok).is_ok(), "{ok}");
        }
        for bad in ["javascript:alert(1)", "localhost", "http://127.0.0.1/", "not a url"] {
            assert!(website(bad).is_err(), "{bad}");
        }
    }
}
