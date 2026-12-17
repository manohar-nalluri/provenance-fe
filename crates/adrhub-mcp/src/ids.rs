//! ID minting (ADR 0002): `<Author Hash>_<Kind>_<Number>_<Functional Name>`.

use sha2::{Digest, Sha256};

/// Longest Functional Name kept in an ID.
pub const MAX_FUNCTIONAL_NAME: usize = 50;

/// What an ID names; each kind has its own counter per author per Project.
#[derive(Debug, Clone, Copy)]
pub enum Kind {
    Adr,
    // Minted by `create_spec` (ticket 07).
    #[allow(dead_code)]
    Spec,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::Adr => "ADR",
            Kind::Spec => "Spec",
        }
    }
}

/// First 8 lowercase hex characters of SHA-256 of the trimmed, lowercased email.
pub fn author_hash(email: &str) -> String {
    let digest = Sha256::digest(email.trim().to_lowercase().as_bytes());
    digest[..4].iter().map(|b| format!("{b:02x}")).collect()
}

/// Lowercase kebab-case of `a-z0-9-`, repeated hyphens collapsed, no leading or trailing
/// hyphen, at most [`MAX_FUNCTIONAL_NAME`] characters. `None` when nothing usable remains.
pub fn functional_name(raw: &str) -> Option<String> {
    let mut name = String::with_capacity(raw.len());
    for c in raw.chars().map(|c| c.to_ascii_lowercase()) {
        let c = if c.is_ascii_lowercase() || c.is_ascii_digit() {
            c
        } else {
            '-'
        };
        if !(c == '-' && (name.is_empty() || name.ends_with('-'))) {
            name.push(c);
        }
    }
    name.truncate(MAX_FUNCTIONAL_NAME);
    let name = name.trim_end_matches('-');
    (!name.is_empty()).then(|| name.to_owned())
}

/// The part of every ID of this author and kind that comes before the Number.
pub fn prefix(hash: &str, kind: Kind) -> String {
    format!("{hash}_{}_", kind.label())
}

/// The Number of an ID that starts with `prefix`, if it has one.
pub fn number(id: &str, prefix: &str) -> Option<u32> {
    let rest = id.strip_prefix(prefix)?;
    let digits = rest.split_once('_').map_or(rest, |(n, _)| n);
    digits.parse().ok()
}

/// Builds an ID; the Number is zero-padded to three digits and grows past 999 naturally.
pub fn mint(prefix: &str, number: u32, functional_name: &str) -> String {
    format!("{prefix}{number:03}_{functional_name}")
}
