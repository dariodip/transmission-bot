use thiserror::Error;
use url::Url;

pub const MAX_MAGNET_LEN: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Magnet {
    pub uri: String,
    pub info_hash: String,
    pub display_name: Option<String>,
}

#[derive(Debug, Error)]
pub enum MagnetError {
    #[error("that does not look like a magnet link")]
    NotMagnet,
    #[error("magnet link is too long")]
    TooLong,
    #[error("magnet links cannot contain whitespace")]
    Whitespace,
    #[error("magnet link has no BitTorrent info hash (xt=urn:btih:...)")]
    MissingInfoHash,
    #[error("magnet link has more than one BitTorrent info hash")]
    MultipleInfoHashes,
    #[error("magnet info hash must be 40 hex characters or 32 base32 characters")]
    InvalidInfoHash,
    #[error("invalid magnet link: {0}")]
    Invalid(String),
}

pub fn looks_like_magnet(text: &str) -> bool {
    text.trim_start()
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("magnet:"))
}

pub fn parse_magnet(raw: &str) -> Result<Magnet, MagnetError> {
    let raw = raw.trim();
    if raw.len() > MAX_MAGNET_LEN {
        return Err(MagnetError::TooLong);
    }
    if raw.chars().any(char::is_whitespace) {
        return Err(MagnetError::Whitespace);
    }
    if !looks_like_magnet(raw) {
        return Err(MagnetError::NotMagnet);
    }

    let url = Url::parse(raw).map_err(|error| MagnetError::Invalid(error.to_string()))?;
    if !url.scheme().eq_ignore_ascii_case("magnet") {
        return Err(MagnetError::NotMagnet);
    }

    let mut hashes = Vec::new();
    let mut display_name = None;

    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "xt" => {
                if value
                    .get(..9)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("urn:btih:"))
                {
                    hashes.push(value[9..].to_owned());
                }
            }
            "dn" if display_name.is_none() && !value.trim().is_empty() => {
                display_name = Some(value.into_owned());
            }
            _ => {}
        }
    }

    let info_hash = match hashes.len() {
        0 => return Err(MagnetError::MissingInfoHash),
        1 => hashes.remove(0),
        _ => return Err(MagnetError::MultipleInfoHashes),
    };

    validate_info_hash(&info_hash)?;

    Ok(Magnet {
        uri: raw.to_owned(),
        info_hash: info_hash.to_ascii_lowercase(),
        display_name,
    })
}

fn validate_info_hash(hash: &str) -> Result<(), MagnetError> {
    let valid = match hash.len() {
        40 => hash.chars().all(|c| c.is_ascii_hexdigit()),
        32 => hash
            .chars()
            .all(|c| matches!(c.to_ascii_uppercase(), 'A'..='Z' | '2'..='7')),
        _ => false,
    };

    if valid {
        Ok(())
    } else {
        Err(MagnetError::InvalidInfoHash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = "0123456789abcdef0123456789abcdef01234567";
    const BASE32: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

    #[test]
    fn parses_hex_hash_and_name() {
        let magnet = parse_magnet(&format!(
            "magnet:?xt=urn:btih:{HEX}&dn=Ubuntu%2024.04&tr=udp%3A%2F%2Ftracker"
        ))
        .unwrap();
        assert_eq!(magnet.info_hash, HEX);
        assert_eq!(magnet.display_name.as_deref(), Some("Ubuntu 24.04"));
    }

    #[test]
    fn parses_base32_hash_case_insensitively() {
        let magnet = parse_magnet(&format!("magnet:?xt=urn:btih:{BASE32}")).unwrap();
        assert_eq!(magnet.info_hash, BASE32.to_ascii_lowercase());
    }

    #[test]
    fn accepts_plus_as_space_in_display_name() {
        let magnet = parse_magnet(&format!("magnet:?xt=urn:btih:{HEX}&dn=Some+Show")).unwrap();
        assert_eq!(magnet.display_name.as_deref(), Some("Some Show"));
    }

    #[test]
    fn rejects_non_magnets() {
        assert!(parse_magnet("https://example.com/foo.torrent").is_err());
        assert!(parse_magnet("xt=urn:btih:abc").is_err());
    }

    #[test]
    fn rejects_missing_or_bad_hash() {
        assert!(parse_magnet("magnet:?dn=name").is_err());
        assert!(parse_magnet("magnet:?xt=urn:btih:abc").is_err());
        assert!(parse_magnet(&format!("magnet:?xt=urn:btih:{}", "z".repeat(40))).is_err());
        assert!(parse_magnet(&format!("magnet:?xt=urn:btih:{HEX}&xt=urn:btih:{HEX}")).is_err());
    }

    #[test]
    fn rejects_whitespace_and_long_input() {
        assert!(parse_magnet(&format!("magnet:?xt=urn:btih:{HEX} extra")).is_err());
        assert!(
            parse_magnet(&format!(
                "magnet:?xt=urn:btih:{HEX}&dn={}",
                "x".repeat(MAX_MAGNET_LEN)
            ))
            .is_err()
        );
    }
}
