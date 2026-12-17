//! PKCE (RFC 7636) values and the Google authorization URL.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use url::Url;

const AUTH_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
/// Only a hint for Google's account picker; the backend enforces the domain.
const DOMAIN_HINT: &str = "foxsense.io";

pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

impl Pkce {
    pub fn generate() -> Self {
        let verifier = random_token();
        let challenge = challenge_for(&verifier);
        Self { verifier, challenge, state: random_token() }
    }
}

fn random_token() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

pub fn challenge_for(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

pub fn authorization_url(client_id: &str, redirect_uri: &str, pkce: &Pkce) -> Url {
    let mut url = Url::parse(AUTH_ENDPOINT).expect("static URL");
    url.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("scope", "openid email profile")
        .append_pair("code_challenge", &pkce.challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &pkce.state)
        .append_pair("hd", DOMAIN_HINT)
        .append_pair("access_type", "offline")
        .append_pair("prompt", "consent");
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_should_match_rfc7636_example() {
        // RFC 7636 appendix B.
        assert_eq!(
            challenge_for("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn authorization_url_should_carry_pkce_and_domain_hint() {
        let p = Pkce::generate();
        let url = authorization_url("cid", "http://127.0.0.1:1234", &p);
        let q: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(q["hd"], "foxsense.io");
        assert_eq!(q["scope"], "openid email profile");
        assert_eq!(q["code_challenge"], p.challenge);
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(q["state"], p.state);
    }
}
