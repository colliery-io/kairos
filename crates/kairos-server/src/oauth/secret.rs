//! The random values of the OAuth server (#459). Each is 32 random bytes, and
//! Kairos keeps only its SHA-256: with that much randomness a slow hash adds
//! nothing (`crate::local_auth`).

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore as _;
use sha2::{Digest, Sha256};

/// The prefix of an access token: it says to the server which check it needs,
/// and to a secret scanner what it found.
pub const ACCESS_PREFIX: &str = "kairos_at_";
pub const REFRESH_PREFIX: &str = "kairos_rt_";
pub const CODE_PREFIX: &str = "kairos_ac_";

/// A new value: `prefix` and 43 characters of base64url.
pub fn generate(prefix: &str) -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    format!("{prefix}{}", URL_SAFE_NO_PAD.encode(bytes))
}

/// What Kairos stores: the hex SHA-256 of the whole value.
pub fn hash(value: &str) -> String {
    Sha256::digest(value.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The S256 challenge of a PKCE verifier (RFC 7636).
pub fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Is this the S256 challenge of some verifier: 32 bytes of base64url?
pub fn is_challenge(value: &str) -> bool {
    value.len() == 43 && URL_SAFE_NO_PAD.decode(value).is_ok()
}

/// Is this a verifier (RFC 7636 4.1): 43 to 128 unreserved characters?
pub fn is_verifier(value: &str) -> bool {
    (43..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

/// Does the bearer have the form of an access token? Such a bearer never goes
/// to the check of the issuer.
pub fn is_access_token(token: &str) -> bool {
    token.starts_with(ACCESS_PREFIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_is_that_of_the_rfc() {
        // RFC 7636, appendix B.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let expected = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert!(is_verifier(verifier));
        assert_eq!(challenge(verifier), expected);
        assert!(is_challenge(expected));
        assert!(!is_challenge(""));
        assert!(!is_challenge(&expected[1..]));
        assert!(!is_challenge(&expected.replace('-', "+")));
        assert!(!is_verifier("short"));
        assert!(!is_verifier(&"a".repeat(129)));
        assert!(!is_verifier(&" ".repeat(43)));
    }

    #[test]
    fn a_value_is_random_and_has_its_prefix() {
        let (a, b) = (generate(ACCESS_PREFIX), generate(ACCESS_PREFIX));
        assert_ne!(a, b);
        assert!(is_access_token(&a));
        assert_eq!(a.len(), ACCESS_PREFIX.len() + 43);
        assert!(!is_access_token(&generate(REFRESH_PREFIX)));
        assert!(is_verifier(&generate("")));
        assert_eq!(hash("a").len(), 64);
    }
}
