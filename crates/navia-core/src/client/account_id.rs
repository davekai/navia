//! the account's id in Navidrome, which stays when its name or the server's address changes. only a native login tells
//! it. Navidrome 0.64 wrote every older id anew, so ids are kept and compared in that form.

use md5::compute as md5;

const DIGITS: &[u8; 62] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
const LENGTH: usize = 22;
/// far longer than any id Navidrome makes.
const LONGEST: usize = 64;

/// 128 bits as Navidrome writes them, in base 62 with leading zeros.
fn encode(bytes: [u8; 16]) -> String {
    let mut n = u128::from_be_bytes(bytes);
    let mut out = [b'0'; LENGTH];
    for digit in out.iter_mut().rev() {
        *digit = DIGITS[(n % 62) as usize];
        n /= 62;
    }
    out.iter().map(|b| *b as char).collect()
}

fn hex(text: &str) -> Option<[u8; 16]> {
    (text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit())).then(|| u128::from_str_radix(text, 16).ok().map(u128::to_be_bytes))?
}

fn digit(b: u8) -> u128 {
    match b {
        b'0'..=b'9' => (b - b'0') as u128,
        b'a'..=b'z' => (b - b'a') as u128 + 10,
        _ => (b - b'A') as u128 + 36,
    }
}

/// the id Navidrome 0.64 made of an older one: a UUID or 32 hex digits in base 62, one over 128 bits hashed. `None` for one
/// already in this form, and for any other shape.
pub fn renewed(id: &str) -> Option<String> {
    let bytes = id.as_bytes();
    match bytes.len() {
        LENGTH if bytes.iter().all(u8::is_ascii_alphanumeric) => {
            let fits = bytes.iter().try_fold(0u128, |n, b| n.checked_mul(62)?.checked_add(digit(*b))).is_some();
            (!fits).then(|| encode(md5(id).0))
        }
        32 => hex(id).map(encode),
        36 if [8, 13, 18, 23].iter().all(|at| bytes[*at] == b'-') => hex(&id.replace('-', "")).map(encode),
        _ => None,
    }
}

/// `id` as Navidrome writes it since 0.64, however it was written before.
pub fn canonical(id: &str) -> String {
    renewed(id).unwrap_or_else(|| id.to_string())
}

/// the name a login answered with: the server takes one typed in other letter case too.
pub(crate) fn name_from_login(reply: &serde_json::Value) -> Option<String> {
    reply.get("username")?.as_str().filter(|n| !n.is_empty()).map(str::to_string)
}

/// the id a login answered with, in its canonical form. `None` for anything that isn't one.
pub(crate) fn from_login(reply: &serde_json::Value) -> Option<String> {
    let id = reply.get("id")?.as_str()?;
    (!id.is_empty() && id.len() <= LONGEST && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))).then(|| canonical(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ids_convert_as_navidrome_converts_them() {
        // from Navidrome's own test of its migration.
        for (old, new) in [
            ("5cLJPkLA5DK2BADhoeotPk", "5cLJPkLA5DK2BADhoeotPk"),
            ("zzzzzzzzzzzzzzzzzzzzzz", "3LyqmwQBm5IRqlVjNYASwb"),
            ("e3b7fc2ae9447bbec37a13bf916e3cf6", "6VHl3uR4kss6sUPKA8Cwnk"),
            ("f47ac10b-58cc-4372-a567-0e02b2c3d479", "7rke2SAWaicSeSYzkhww6R"),
            ("aB3xY9kQz1", "aB3xY9kQz1"),
            ("", ""),
            // the largest 128-bit value, and one above it.
            ("7N42dgm5tFLK9N8MT7fHC7", "7N42dgm5tFLK9N8MT7fHC7"),
            ("f47ac10b_58cc_4372_a567_0e02b2c3d479", "f47ac10b_58cc_4372_a567_0e02b2c3d479"),
            ("zzb7fc2ae9447bbec37a13bf916e3cf6", "zzb7fc2ae9447bbec37a13bf916e3cf6"),
        ] {
            assert_eq!(canonical(old), new);
            assert_eq!(canonical(new), new, "once is enough");
        }
        assert_ne!(canonical("7N42dgm5tFLK9N8MT7fHC8"), "7N42dgm5tFLK9N8MT7fHC8");
    }

    #[test]
    fn only_a_plain_id_is_taken_from_a_login() {
        assert_eq!(from_login(&json!({"id": "f47ac10b-58cc-4372-a567-0e02b2c3d479"})).as_deref(), Some("7rke2SAWaicSeSYzkhww6R"));
        for odd in [json!({}), json!({"id": ""}), json!({"id": 7}), json!({"id": null}), json!({"id": "../x"}), json!({"id": "a".repeat(65)}), json!("id")] {
            assert_eq!(from_login(&odd), None, "{odd}");
        }
    }
}
