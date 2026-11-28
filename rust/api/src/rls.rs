//! The database row-level-security bypass key.
//!
//! The policies accept the cross-tenant bypass only alongside a key derived from the runtime
//! login's password, so SQL that runs for one tenant cannot turn the bypass on itself. Node
//! derives the same value in `rlsBypassKey` in `packages/db/src/database/row-security.ts`:
//! lowercase hex `HMAC-SHA256(password, "rakazo rls bypass")`, where the password comes from the
//! `password` query parameter when present and otherwise from the URL's userinfo, percent-decoded
//! exactly as Node decodes it.

use hmac::{Hmac, Mac};
use sha2::Sha256;
use url::Url;

type HmacSha256 = Hmac<Sha256>;

const BYPASS_MESSAGE: &[u8] = b"rakazo rls bypass";
const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";

/// The key the database checks beside `app.rls_bypass`, or `""` when the connection string names
/// no usable password (a runtime login with no password keeps the plain bypass).
pub fn rls_bypass_key(database_url: &str) -> String {
    let Some(password) = runtime_password(database_url) else {
        return String::new();
    };
    if password.is_empty() {
        return String::new();
    }
    let Ok(mut mac) = HmacSha256::new_from_slice(password.as_bytes()) else {
        // HMAC accepts every key length, so this has no reachable cause.
        return String::new();
    };
    mac.update(BYPASS_MESSAGE);
    hex::encode(mac.finalize().into_bytes())
}

/// Node's `credentials(connectionString).password`: a `password` query parameter wins over the
/// userinfo, and the chosen value is percent-decoded. A malformed escape or invalid UTF-8 makes
/// Node discard both, which is no password here.
fn runtime_password(database_url: &str) -> Option<String> {
    let normalized = normalize_connection_string(database_url);
    let url = Url::parse(&normalized).ok()?;
    if let Some((_, value)) = url.query_pairs().find(|(name, _)| name == "password") {
        let value = value.into_owned();
        if !value.is_empty() {
            return Some(value);
        }
    }
    let password = url.password()?;
    decode_uri_component(password)
}

/// Node escapes a connection string before parsing it when it contains a space or a malformed
/// percent escape, then keeps escapes that already name two digits. This mirrors that exactly.
fn normalize_connection_string(value: &str) -> String {
    if !needs_normalization(value) {
        return value.to_string();
    }
    unescape_digits_after_percent_25(&encode_uri(value))
}

fn needs_normalization(value: &str) -> bool {
    let bytes = value.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b' ' {
            return true;
        }
        if *byte != b'%' {
            continue;
        }
        match bytes.get(index + 1) {
            None => {}
            Some(next) if !next.is_ascii_hexdigit() => return true,
            Some(_)
                if bytes
                    .get(index + 2)
                    .is_some_and(|third| !third.is_ascii_hexdigit()) =>
            {
                return true;
            }
            Some(_) => {}
        }
    }
    false
}

/// JavaScript's `encodeURI`: everything but the unreserved and reserved characters becomes UTF-8
/// percent escapes with uppercase hex digits. `%` itself is escaped; the caller undoes `%25XY`.
fn encode_uri(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for character in value.chars() {
        if is_encode_uri_safe(character) {
            encoded.push(character);
            continue;
        }
        let mut buffer = [0u8; 4];
        for byte in character.encode_utf8(&mut buffer).as_bytes() {
            encoded.push('%');
            encoded.push(HEX_UPPER[(byte >> 4) as usize] as char);
            encoded.push(HEX_UPPER[(byte & 0x0f) as usize] as char);
        }
    }
    encoded
}

/// The characters `encodeURI` leaves as they are.
fn is_encode_uri_safe(character: char) -> bool {
    character.is_ascii_alphanumeric()
        || matches!(
            character,
            ';' | ','
                | '/'
                | '?'
                | ':'
                | '@'
                | '&'
                | '='
                | '+'
                | '$'
                | '-'
                | '_'
                | '.'
                | '!'
                | '~'
                | '*'
                | '\''
                | '('
                | ')'
                | '#'
        )
}

/// Node's `.replace(/%25(\d\d)/g, "%$1")`: only a `%25` followed by two ASCII decimal digits is
/// unwrapped. A hex letter after `%25` stays double-encoded, which is why `%2F` in a normalized
/// URL keeps its literal escape instead of becoming a slash.
fn unescape_digits_after_percent_25(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut unescaped = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && bytes.get(index + 1) == Some(&b'2')
            && bytes.get(index + 2) == Some(&b'5')
            && bytes.get(index + 3).is_some_and(u8::is_ascii_digit)
            && bytes.get(index + 4).is_some_and(u8::is_ascii_digit)
        {
            unescaped.push(b'%');
            unescaped.push(bytes[index + 3]);
            unescaped.push(bytes[index + 4]);
            index += 5;
        } else {
            unescaped.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(unescaped).unwrap_or_default()
}

/// JavaScript's `decodeURIComponent`: a malformed escape or invalid UTF-8 fails.
fn decode_uri_component(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'%' {
            decoded.push(bytes[index]);
            index += 1;
            continue;
        }
        let high = hex_value(*bytes.get(index + 1)?)?;
        let low = hex_value(*bytes.get(index + 2)?)?;
        decoded.push((high << 4) | low);
        index += 3;
    }
    String::from_utf8(decoded).ok()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{rls_bypass_key, unescape_digits_after_percent_25};

    // Vectors produced with Node 24.15's `rlsBypassKey` from the repository.
    const PASSWORD: &str = "availability-runtime-password";
    const PASSWORD_KEY: &str = "ecbaf4cef57df0bf133d76c348c7765600e38a849f528d570022426f32a7a4c9";

    #[test]
    fn derives_node_bytes_for_a_plain_password() {
        assert_eq!(
            rls_bypass_key(&format!(
                "postgres://rakazo_app:{PASSWORD}@127.0.0.1:55440/rakazo"
            )),
            PASSWORD_KEY
        );
    }

    #[test]
    fn matches_node_for_every_url_shape() {
        for (url, expected) in [
            (
                "postgres://u:p@ss@h/db",
                "2d9ca0ed38adb946529a5b1d159ca9052323af5e2232f85abb947bcd10302b81",
            ),
            (
                "postgres://u@h/db?password=q%2Fw",
                "7eb9dbd91249c0b10784584c1df141c1472244859447a92e2c4b1c1194661308",
            ),
            (
                "postgres://u:info@h/db?password=",
                "964026814d147e98c824444189de23326db4476e594dd9da95c09c446ac62178",
            ),
            (
                "postgres://u:pa ss@h/db",
                "8615c24b2782cb566188277f8bd08ed03e9d82ae329b1e7aaa8ce46e047a471b",
            ),
            (
                "postgres://u:pa%ss@h/db",
                "98d1ce39373ca128a85974a738c2487635cb419b1e384574c9935f90f6329cbf",
            ),
            (
                "postgres://u:p%2Fq@h/db",
                "610bbf9416731ce6361c393be62f86268478294fbf9f2394ba68640eb933643e",
            ),
            (
                "postgres://u:p%40ss@h/db",
                "2d9ca0ed38adb946529a5b1d159ca9052323af5e2232f85abb947bcd10302b81",
            ),
            (
                "postgres://u:p%zz@h/db",
                "90d3f12be344e15303232f0738b6f76be019cbc9641a633ed0bb47dd41fd7cad",
            ),
        ] {
            assert_eq!(rls_bypass_key(url), expected, "{url}");
        }
    }

    #[test]
    fn normalized_urls_keep_hex_escapes_double_encoded() {
        // A space or a malformed escape sends Node through `encodeURI`, which turns `%` into
        // `%25`; only decimal digits after `%25` are unwrapped, so `%2F`, `%2A`, and `%c3%a9`
        // stay literal text in the password. Keys generated with Node 24.15's `rlsBypassKey`.
        for (url, expected) in [
            (
                "postgres://u:p%2Fq@h/db ",
                "8fb5f22a53081af2cf6225aa09c9444330cec02c1e872ed78970a5a6e189729a",
            ),
            (
                "postgres://u:p%2Fq@h/db%zz",
                "8fb5f22a53081af2cf6225aa09c9444330cec02c1e872ed78970a5a6e189729a",
            ),
            (
                "postgres://u:p%2Aq@h/db ",
                "e86cc373007b8b3fda3504bd3127d5d75534c70df4fd902b7c003df80fd49be2",
            ),
            (
                "postgres://u:p%2Aq@h/db%zz",
                "e86cc373007b8b3fda3504bd3127d5d75534c70df4fd902b7c003df80fd49be2",
            ),
            (
                "postgres://u:p%c3%a9q@h/db ",
                "4b7ff0b965abf76e840c8763c974859bb3a90cf15b0f8f161c496a80dff321d7",
            ),
            (
                "postgres://u:p%c3%a9q@h/db%zz",
                "4b7ff0b965abf76e840c8763c974859bb3a90cf15b0f8f161c496a80dff321d7",
            ),
            (
                "postgres://u:p%25ab@h/db ",
                "7c65ec2c688cb87ebdb4530978ef58379b47dabfa7e66e1c784d76c5e24ebe93",
            ),
        ] {
            assert_eq!(rls_bypass_key(url), expected, "{url}");
        }
    }

    #[test]
    fn percent_25_unwraps_only_decimal_digits() {
        assert_eq!(unescape_digits_after_percent_25("%2512"), "%12");
        assert_eq!(unescape_digits_after_percent_25("%2599"), "%99");
        assert_eq!(unescape_digits_after_percent_25("%25ab"), "%25ab");
        assert_eq!(unescape_digits_after_percent_25("%25A1"), "%25A1");
        assert_eq!(unescape_digits_after_percent_25("%252F"), "%252F");
    }

    #[test]
    fn no_usable_password_yields_no_key() {
        for url in [
            "postgres://u@h/db",
            "postgres://u@h/db?password=",
            "postgres://u:p%ff@h/db",
            "postgres://u:p%c3%28@h/db",
            "not a url",
        ] {
            assert_eq!(rls_bypass_key(url), "", "{url}");
        }
    }
}
