//! The id shape Prisma's `cuid()` default produces.
//!
//! `c`, 8 base36 time digits, 4 counter digits, 4 process-fingerprint digits, and 8 random digits.
//! Only the shape is contractual; ids are normalized in comparisons.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const ID_BLOCK: u32 = 36 * 36 * 36 * 36;
const ID_RANDOM: u64 = 36 * 36 * 36 * 36 * 36 * 36 * 36 * 36;

static COUNTER: AtomicU32 = AtomicU32::new(0);
static ID_SEED: OnceLock<(u32, u32)> = OnceLock::new();

/// A fresh id with the shape Prisma's `cuid()` default writes.
pub fn new_cuid(now_ms: u64) -> String {
    let (counter_start, fingerprint) = *ID_SEED.get_or_init(|| {
        (
            rand::random::<u32>() % ID_BLOCK,
            rand::random::<u32>() % ID_BLOCK,
        )
    });
    let counter = counter_start.wrapping_add(COUNTER.fetch_add(1, Ordering::Relaxed)) % ID_BLOCK;
    let random = rand::random::<u64>() % ID_RANDOM;
    format!(
        "c{}{}{}{}",
        base36(now_ms, 8),
        base36(u64::from(counter), 4),
        base36(u64::from(fingerprint), 4),
        base36(random, 8)
    )
}

/// Milliseconds since the Unix epoch, or 0 when the clock is before it.
pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// Lowercase base36, zero-padded to `width`; a wider value keeps its last `width` digits, as
/// Node's `padStart(8, "0").slice(-8)` time prefix does.
pub fn base36(mut value: u64, width: usize) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut buffer = [b'0'; 16];
    let mut start = buffer.len();
    while value > 0 && start > 0 {
        start -= 1;
        buffer[start] = DIGITS[(value % 36) as usize];
        value /= 36;
    }
    let text = std::str::from_utf8(&buffer[start..]).unwrap_or("0");
    let digits = if text.len() > width {
        &text[text.len() - width..]
    } else {
        text
    };
    let mut out = String::with_capacity(width);
    for _ in digits.len()..width {
        out.push('0');
    }
    out.push_str(digits);
    out
}

#[cfg(test)]
mod tests {
    use super::{base36, new_cuid};

    #[test]
    fn generated_ids_keep_the_cuid_shape() {
        for _ in 0..100 {
            let id = new_cuid(1_792_000_000_000);
            assert_eq!(id.len(), 25, "{id}");
            assert!(id.starts_with('c'), "{id}");
            assert!(
                id.bytes()
                    .all(|byte| byte.is_ascii_digit() || byte.is_ascii_lowercase()),
                "{id}"
            );
        }
        assert_ne!(new_cuid(1_792_000_000_000), new_cuid(1_792_000_000_000));
    }

    #[test]
    fn base36_pads_and_truncates_like_node() {
        assert_eq!(base36(1_792_000_000_000, 8), "mv8ej5ds");
        assert_eq!(base36(0, 4), "0000");
        // A wider value keeps its last `width` digits, as Node's slice(-width) does.
        assert_eq!(base36(u64::from(u32::MAX), 4), "41z3");
        assert_eq!(base36(u64::from(u32::MAX), 4).len(), 4);
    }
}
