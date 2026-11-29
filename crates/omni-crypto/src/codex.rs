//! Codex's derived identifiers.

use hmac::{Hmac, KeyInit as _, Mac as _};
use sha1::Sha1;
use sha2::{Digest as _, Sha256};

pub const NAMESPACE_OID: &str = "6ba7b812-9dad-11d1-80b4-00c04fd430c8";

/// 2026-10-01T00:00:00Z in epoch ms: the end of the window derived v7 instants fall in.
const WINDOW_END_MS: u64 = 1_790_812_800_000;
const WINDOW_MS: u64 = 365 * 24 * 60 * 60 * 1000;

const HEX: &[u8; 16] = b"0123456789abcdef";

/// `8-4-4-4-12` lowercase hex, written in one pass.
fn format_uuid(b: &[u8; 16]) -> String {
    let mut out = String::with_capacity(36);
    for (i, byte) in b.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0xf)]));
    }
    out
}

fn with_version(bytes: &[u8], version: u8) -> [u8; 16] {
    let mut out = [0u8; 16];
    out.copy_from_slice(&bytes[..16]);
    out[6] = (out[6] & 0x0f) | (version << 4);
    out[8] = (out[8] & 0x3f) | 0x80;
    out
}

fn sha256(seed: &str) -> [u8; 32] {
    Sha256::digest(seed.as_bytes()).into()
}

/// The first six bytes, big-endian.
fn read_u48(bytes: &[u8]) -> u64 {
    bytes[..6]
        .iter()
        .fold(0u64, |acc, b| (acc << 8) | u64::from(*b))
}

/// RFC 4122 UUIDv5. `namespace` is hex-decoded after stripping dashes.
pub fn uuid_v5(namespace: &str, name: &str) -> String {
    let ns_hex: String = namespace.chars().filter(|c| *c != '-').collect();
    let ns = crate::field::unhex(&ns_hex.to_ascii_lowercase()).unwrap_or_default();
    let mut hasher = Sha1::new();
    hasher.update(&ns);
    hasher.update(name.as_bytes());
    format_uuid(&with_version(&hasher.finalize(), 5))
}

/// A random v4 UUID in lowercase hex.
pub fn random_uuid_v4() -> String {
    format_uuid(&with_version(&rand::random::<[u8; 16]>(), 4))
}

/// A UUIDv4-shaped digest of `seed`.
pub fn uuid_v4_from(seed: &str) -> String {
    format_uuid(&with_version(&sha256(seed), 4))
}

/// A UUIDv7-shaped id: `timestamp_ms` in the first 48 bits, the rest from a
/// digest of `seed`. `timestamp_ms` is an f64; negatives clamp to 0 and
/// fractions floor.
pub fn uuid_v7_from(seed: &str, timestamp_ms: f64) -> String {
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&sha256(seed)[..16]);
    let mut ts = timestamp_ms.floor().max(0.0);
    for i in (0..6).rev() {
        // `ts % 256` is an integral value in 0..256.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            bytes[i] = (ts % 256.0) as u8;
        }
        ts = (ts / 256.0).floor();
    }
    format_uuid(&with_version(&bytes, 7))
}

/// A stable thread id for a conversation seed, its instant drawn into the past window.
pub fn thread_id_from(seed: &str) -> String {
    let digest = sha256(&format!("thread:{seed}"));
    let offset = read_u48(&digest) % WINDOW_MS;
    #[allow(clippy::cast_precision_loss)]
    let instant = (WINDOW_END_MS - WINDOW_MS + offset) as f64;
    uuid_v7_from(seed, instant)
}

/// The instant a thread id names: a past v7 is used as is, anything else derived.
pub fn thread_instant(thread_id: &str, now: f64) -> f64 {
    let hex: String = thread_id.chars().filter(|c| *c != '-').collect();
    let is_v7 = hex.as_bytes().get(12) == Some(&b'7');
    // The leading hex digits (at most 12) are the timestamp.
    let head: String = hex
        .chars()
        .take(12)
        .take_while(char::is_ascii_hexdigit)
        .collect();
    if is_v7
        && !head.is_empty()
        && let Ok(ts) = u64::from_str_radix(&head, 16)
    {
        #[allow(clippy::cast_precision_loss)]
        let ts = ts as f64;
        if ts <= now {
            return ts;
        }
    }
    let digest = sha256(&format!("thread:{thread_id}"));
    #[allow(clippy::cast_precision_loss)]
    let derived = (WINDOW_END_MS - WINDOW_MS + read_u48(&digest) % WINDOW_MS) as f64;
    derived
}

/// `seed` keyed with the credential's salt: HMAC-SHA256 hex with the salt's
/// **ASCII bytes** as the key.
pub fn keyed(salt: Option<&str>, seed: &str) -> String {
    let Some(salt) = salt else {
        return seed.to_owned();
    };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(salt.as_bytes()) else {
        return seed.to_owned();
    };
    mac.update(seed.as_bytes());
    crate::hex_lower(&mac.finalize().into_bytes())
}

/// [`keyed`] under one salt for several seeds: the HMAC key schedule runs once
/// and every seed starts from a copy of it. Holds key material: build one per
/// request, never keep it beyond.
#[derive(Clone)]
pub struct Keyed(Option<Hmac<Sha256>>);

impl Keyed {
    /// `None`, like a key HMAC refuses, leaves seeds unkeyed, as [`keyed`] does.
    pub fn new(salt: Option<&str>) -> Self {
        Self(salt.and_then(|s| Hmac::<Sha256>::new_from_slice(s.as_bytes()).ok()))
    }

    /// `keyed(salt, seed)`.
    pub fn hex(&self, seed: &str) -> String {
        match &self.0 {
            Some(mac) => {
                let mut mac = mac.clone();
                mac.update(seed.as_bytes());
                crate::hex_lower(&mac.finalize().into_bytes())
            }
            None => seed.to_owned(),
        }
    }

    /// `uuid_v4_from(&keyed(salt, seed))` for the seed `parts` concatenated,
    /// without building the seed or the keyed hex as strings.
    pub fn uuid_v4(&self, parts: &[&str]) -> String {
        let mut digest = Sha256::new();
        match &self.0 {
            Some(mac) => {
                let mut mac = mac.clone();
                for part in parts {
                    mac.update(part.as_bytes());
                }
                let mut hex = [0u8; 64];
                for (pair, byte) in hex
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip(mac.finalize().into_bytes())
                {
                    pair[0] = HEX[usize::from(byte >> 4)];
                    pair[1] = HEX[usize::from(byte & 0xf)];
                }
                digest.update(hex);
            }
            None => {
                for part in parts {
                    digest.update(part.as_bytes());
                }
            }
        }
        format_uuid(&with_version(&digest.finalize(), 4))
    }
}

/// Codex's per-thread namespace: UUIDv5 of the thread id under `NAMESPACE_OID`.
pub fn prefix_namespace(thread_id: &str) -> String {
    uuid_v5(NAMESPACE_OID, thread_id)
}

#[cfg(test)]
mod random_tests {
    #[test]
    fn random_v4_has_the_rfc_shape_and_differs() {
        let a = super::random_uuid_v4();
        assert_eq!(a.len(), 36);
        assert_eq!(a.matches('-').count(), 4);
        assert_eq!(&a[14..15], "4");
        assert!(matches!(&a[19..20], "8" | "9" | "a" | "b"));
        assert!(
            a.bytes()
                .all(|b| b == b'-' || b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        assert_ne!(a, super::random_uuid_v4());
    }
}

#[cfg(test)]
mod keyed_tests {
    use super::{Keyed, keyed, uuid_v4_from, uuid_v5};

    /// Computed outside this crate (Python `hmac`, `hashlib`, `uuid`).
    #[test]
    fn derived_ids_match_independent_vectors() {
        let seed = "session:conversation:c1";
        let mac = "32de69327eb88ca12c9824b279c8a3d5b46962ee921800ef888628037ea41e3e";
        assert_eq!(keyed(Some("salt-1"), seed), mac);
        assert_eq!(uuid_v4_from(mac), "115cab9a-aac1-441b-a3e0-ad11289a5cc6");
        assert_eq!(
            uuid_v4_from("plain seed"),
            "77141ba1-e41d-44d7-a124-559f2524f38d"
        );
        assert_eq!(
            uuid_v5(super::NAMESPACE_OID, "thread-1"),
            "292a7f83-2e49-551f-82c0-9bee97237bc0"
        );
        let keyed = Keyed::new(Some("salt-1"));
        assert_eq!(keyed.hex(seed), mac);
        assert_eq!(
            keyed.uuid_v4(&["session:", "conversation:", "c1"]),
            "115cab9a-aac1-441b-a3e0-ad11289a5cc6"
        );
        assert_eq!(
            Keyed::new(None).uuid_v4(&["plain", " ", "seed"]),
            "77141ba1-e41d-44d7-a124-559f2524f38d"
        );
    }

    /// One `Keyed` asked for several seeds in turn gives what a fresh
    /// [`keyed`] gives for each: no seed leaks into the next.
    #[test]
    fn a_shared_key_schedule_matches_keyed_seed_after_seed() {
        let long = "x".repeat(200);
        let salts = [None, Some(""), Some("s"), Some(&*long)];
        let seeds: [&[&str]; 5] = [
            &["session:", "first-user:hi\n"],
            &["prompt:", "first-user:hi\n", ":", "2"],
            &[],
            &["", "a", ""],
            &[&long, "é", &long],
        ];
        for salt in salts {
            let shared = Keyed::new(salt);
            for parts in seeds {
                let seed = parts.concat();
                assert_eq!(shared.hex(&seed), keyed(salt, &seed), "{salt:?} {seed}");
                assert_eq!(
                    shared.uuid_v4(parts),
                    uuid_v4_from(&keyed(salt, &seed)),
                    "{salt:?} {seed}"
                );
            }
        }
    }
}
