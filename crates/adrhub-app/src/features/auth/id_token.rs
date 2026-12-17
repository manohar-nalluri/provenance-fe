//! Reads the claims of a Google ID token. The signature is NOT checked here:
//! the backend verifies it, and the app only needs the display identity and expiry.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Claims {
    pub email: String,
    pub exp: u64,
    /// Google account display name; present only when the `profile` scope was granted.
    #[serde(default)]
    pub name: Option<String>,
    /// Google account photo URL; present only when the `profile` scope was granted.
    #[serde(default)]
    pub picture: Option<String>,
}

pub fn parse(token: &str) -> Option<Claims> {
    let payload = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
pub(super) fn fake_token(email: &str, exp: u64) -> String {
    let payload = URL_SAFE_NO_PAD.encode(format!(r#"{{"email":"{email}","exp":{exp}}}"#));
    format!("h.{payload}.s")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_should_read_email_and_exp() {
        let c = parse(&fake_token("sam@foxsense.io", 123)).unwrap();
        assert_eq!(c, Claims { email: "sam@foxsense.io".into(), exp: 123, name: None, picture: None });
    }

    #[test]
    fn parse_should_read_the_google_name_and_picture_when_present() {
        let payload = URL_SAFE_NO_PAD.encode(
            r#"{"email":"sam@foxsense.io","exp":1,"name":"Sam Bantham","picture":"https://lh3.googleusercontent.com/a/x"}"#,
        );
        let c = parse(&format!("h.{payload}.s")).unwrap();
        assert_eq!(c.name.as_deref(), Some("Sam Bantham"));
        assert_eq!(c.picture.as_deref(), Some("https://lh3.googleusercontent.com/a/x"));
    }

    #[test]
    fn parse_should_reject_garbage() {
        assert_eq!(parse("nope"), None);
        assert_eq!(parse("a.!!!.c"), None);
    }
}
