//! Small dependency-free helpers: wall-clock, stable digests, opaque ids.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Unix time in milliseconds; 0 when the clock is before the epoch.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// FNV-1a over two different offsets, rendered as 32 hex digits. Used for
/// state tokens and content digests where a stable, collision-resistant
/// fingerprint of short strings is enough.
pub fn digest(parts: &[&str]) -> String {
    const OFFS: [u64; 2] = [0xcbf2_9ce4_8422_2325, 0x9e37_79b9_7f4a_7c15];
    let mut h = OFFS;
    for p in parts {
        for b in p.bytes().chain(std::iter::once(0x1f)) {
            for hi in h.iter_mut() {
                *hi ^= u64::from(b);
                *hi = hi.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    format!("{:016x}{:016x}", h[0], h[1])
}

/// A fresh opaque id. Unique per process and per call; not a secret.
pub fn new_id(prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let stack = &seq as *const u64 as usize;
    let raw = format!("{}|{}|{}|{}|{}", prefix, nanos, seq, std::process::id(), stack);
    format!("{prefix}_{}", digest(&[&raw]))
}
