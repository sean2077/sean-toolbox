//! Multi-algorithm hashing and HMAC computation.

use blake2::{Blake2b, Digest as BlakeDigest, digest::consts::U32};
use hmac::{Hmac, Mac};
use md5::Md5;
use sha1::Sha1;
use sha2::{Sha256, Sha384, Sha512};

type HmacMd5 = Hmac<Md5>;
type HmacSha1 = Hmac<Sha1>;
type HmacSha256 = Hmac<Sha256>;
type HmacSha384 = Hmac<Sha384>;
type HmacSha512 = Hmac<Sha512>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HashRow {
    pub algorithm: &'static str,
    pub value: String,
}

pub fn compute_hashes(input: &str, hmac_key: &str, uppercase: bool) -> Vec<HashRow> {
    let bytes = input.as_bytes();
    let format_hex = |raw: &[u8]| {
        let s = hex::encode(raw);
        if uppercase { s.to_ascii_uppercase() } else { s }
    };

    if hmac_key.is_empty() {
        let crc = crc32fast::hash(bytes);
        let crc_str = if uppercase {
            format!("{crc:08X}")
        } else {
            format!("{crc:08x}")
        };
        let mut blake = Blake2b::<U32>::new();
        blake.update(bytes);
        vec![
            HashRow {
                algorithm: "MD5",
                value: format_hex(&Md5::digest(bytes)),
            },
            HashRow {
                algorithm: "SHA-1",
                value: format_hex(&Sha1::digest(bytes)),
            },
            HashRow {
                algorithm: "SHA-256",
                value: format_hex(&Sha256::digest(bytes)),
            },
            HashRow {
                algorithm: "SHA-384",
                value: format_hex(&Sha384::digest(bytes)),
            },
            HashRow {
                algorithm: "SHA-512",
                value: format_hex(&Sha512::digest(bytes)),
            },
            HashRow {
                algorithm: "BLAKE2b-256",
                value: format_hex(&blake.finalize()),
            },
            HashRow {
                algorithm: "CRC32",
                value: crc_str,
            },
        ]
    } else {
        let key = hmac_key.as_bytes();
        vec![
            HashRow {
                algorithm: "HMAC-MD5",
                value: format_hex(&hmac_digest::<HmacMd5>(key, bytes)),
            },
            HashRow {
                algorithm: "HMAC-SHA1",
                value: format_hex(&hmac_digest::<HmacSha1>(key, bytes)),
            },
            HashRow {
                algorithm: "HMAC-SHA256",
                value: format_hex(&hmac_digest::<HmacSha256>(key, bytes)),
            },
            HashRow {
                algorithm: "HMAC-SHA384",
                value: format_hex(&hmac_digest::<HmacSha384>(key, bytes)),
            },
            HashRow {
                algorithm: "HMAC-SHA512",
                value: format_hex(&hmac_digest::<HmacSha512>(key, bytes)),
            },
        ]
    }
}

fn hmac_digest<M: Mac + hmac::digest::KeyInit>(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = <M as Mac>::new_from_slice(key).expect("HMAC accepts keys of any size");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_known_digest_vectors() {
        let rows = compute_hashes("hello", "", false);
        assert_eq!(
            rows.iter().find(|r| r.algorithm == "MD5").unwrap().value,
            "5d41402abc4b2a76b9719d911017c592"
        );
        assert_eq!(
            rows.iter().find(|r| r.algorithm == "SHA-1").unwrap().value,
            "aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d"
        );
        assert_eq!(
            rows.iter()
                .find(|r| r.algorithm == "SHA-256")
                .unwrap()
                .value,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        assert_eq!(
            rows.iter().find(|r| r.algorithm == "CRC32").unwrap().value,
            "3610a686"
        );
    }

    #[test]
    fn matches_rfc_hmac_sha256_vector() {
        let rows = compute_hashes("The quick brown fox jumps over the lazy dog", "key", false);
        assert_eq!(
            rows.iter()
                .find(|r| r.algorithm == "HMAC-SHA256")
                .unwrap()
                .value,
            "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
        );
    }
}
