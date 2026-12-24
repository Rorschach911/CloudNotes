use sha2::{Digest, Sha256};

/// Base62 alphabet strictly ordered by ASCII code point (`0-9` < `A-Z` < `a-z`)
/// so standard SQLite BINARY lexicographical `ORDER BY order_key ASC` matches numeric order.
pub const BASE62_ALPHABET: &[u8; 62] =
    b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// Recommended max key length threshold before triggering local sibling rebalance (DESIGN-02 §4).
pub const REBALANCE_MAX_KEY_LEN: usize = 32;

const MID_DIGIT: usize = 31; // 'V'

#[inline]
fn char_to_digit(b: u8) -> usize {
    match b {
        b'0'..=b'9' => (b - b'0') as usize,
        b'A'..=b'Z' => (b - b'A') as usize + 10,
        b'a'..=b'z' => (b - b'a') as usize + 36,
        _ => 0,
    }
}

#[inline]
fn digit_to_char(d: usize) -> char {
    BASE62_ALPHABET[d.min(61)] as char
}

/// Derive a deterministic 2-character device jitter suffix in `1..=61` (never `'0'`),
/// ensuring offline concurrent midpoint insertions from different devices never collide.
pub fn device_jitter(device_id: &str) -> [char; 2] {
    let mut hasher = Sha256::new();
    hasher.update(b"cn-frac-jitter-v1:");
    hasher.update(device_id.as_bytes());
    let digest = hasher.finalize();
    // Map to 1..=61 so generated keys never end in '0'
    let d0 = (digest[0] as usize % 61) + 1;
    let d1 = (digest[1] as usize % 61) + 1;
    [digit_to_char(d0), digit_to_char(d1)]
}

fn push_jitter(s: &mut String, jitter: [char; 2]) {
    s.push(jitter[0]);
    s.push(jitter[1]);
}

/// Generate a Base62 fractional index strictly ordered between `prev` and `next` (DESIGN-02 §4).
///
/// Guarantees:
/// - `prev.is_some()` => `prev < result`
/// - `next.is_some()` => `result < next`
/// - Deterministic 2-char device jitter suffix avoids offline midpoint collisions across devices
/// - Never produces trailing `'0'` characters, ensuring infinite subdivision density
pub fn key_between(prev: Option<&str>, next: Option<&str>, device_id: &str) -> String {
    let jitter = device_jitter(device_id);

    let prev = prev.filter(|s| !s.is_empty());
    let next = next.filter(|s| !s.is_empty());

    match (prev, next) {
        (None, None) => {
            let mut out = String::with_capacity(3);
            out.push(digit_to_char(MID_DIGIT));
            push_jitter(&mut out, jitter);
            out
        }
        (Some(a), None) => key_after(a, jitter),
        (None, Some(b)) => key_before(b, jitter),
        (Some(a), Some(b)) => {
            if a >= b {
                // Defensive fallback if caller passes inverted/equal bounds: step after `a`
                return key_after(a, jitter);
            }
            key_strictly_between(a, b, jitter)
        }
    }
}

fn key_after(a: &str, jitter: [char; 2]) -> String {
    let bytes = a.as_bytes();
    // Find first digit < 61 ('z') so sequential appends stay constant length when possible
    for (i, &b) in bytes.iter().enumerate() {
        let d = char_to_digit(b);
        if d < 61 {
            let mut out = String::with_capacity(i + 3);
            out.push_str(&a[..i]);
            out.push(digit_to_char(d + 1));
            push_jitter(&mut out, jitter);
            return out;
        }
    }
    // All 'z's: extend with midpoint + jitter
    let mut out = String::with_capacity(a.len() + 3);
    out.push_str(a);
    out.push(digit_to_char(MID_DIGIT));
    push_jitter(&mut out, jitter);
    out
}

fn key_before(b: &str, jitter: [char; 2]) -> String {
    let bytes = b.as_bytes();
    for (i, &ch) in bytes.iter().enumerate() {
        let d = char_to_digit(ch);
        if d > 1 {
            let mut out = String::with_capacity(i + 3);
            out.push_str(&b[..i]);
            out.push(digit_to_char(d - 1));
            push_jitter(&mut out, jitter);
            return out;
        }
        if d == 1 {
            // Drop to '0' at position i and append 'V' + jitter -> strictly < b and no trailing '0'
            let mut out = String::with_capacity(i + 4);
            out.push_str(&b[..i]);
            out.push('0');
            out.push(digit_to_char(MID_DIGIT));
            push_jitter(&mut out, jitter);
            return out;
        }
    }
    // Degenerate all-'0' external input: still return a valid prefix + jitter
    let mut out = String::with_capacity(b.len() + 3);
    out.push('0');
    out.push(digit_to_char(MID_DIGIT));
    push_jitter(&mut out, jitter);
    out
}

fn key_strictly_between(a: &str, b: &str, jitter: [char; 2]) -> String {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let mut out = String::with_capacity(a.len().max(b.len()) + 4);

    let mut i = 0usize;
    loop {
        let da = if i < ab.len() { char_to_digit(ab[i]) } else { 0 };
        let db = if i < bb.len() {
            char_to_digit(bb[i])
        } else {
            62
        };

        if da == db {
            out.push(digit_to_char(da));
            i += 1;
            continue;
        }

        if db > da + 1 {
            // Room for a strict midpoint digit at index `i`: any suffix preserves a < out < b
            let mid = da + (db - da) / 2;
            out.push(digit_to_char(mid));
            push_jitter(&mut out, jitter);
            return out;
        }

        // db == da + 1: push `da` so `out` is already guaranteed `< b`,
        // then step strictly above the remainder of `a`.
        out.push(digit_to_char(da));
        i += 1;

        while i < ab.len() {
            let rem_a = char_to_digit(ab[i]);
            if rem_a < 61 {
                let mid = rem_a + (62 - rem_a) / 2;
                out.push(digit_to_char(mid));
                push_jitter(&mut out, jitter);
                return out;
            }
            out.push('z');
            i += 1;
        }

        // Exhausted `a`: extending with midpoint + jitter yields a < out < b
        out.push(digit_to_char(MID_DIGIT));
        push_jitter(&mut out, jitter);
        return out;
    }
}

/// Returns `true` if any key exceeds the rebalance length threshold (32 chars per DESIGN-02 §4).
pub fn needs_rebalance<S: AsRef<str>>(keys: &[S]) -> bool {
    keys.iter().any(|k| k.as_ref().len() > REBALANCE_MAX_KEY_LEN)
}

/// Generate `n` evenly spaced, strictly ascending Base62 keys suitable for initial bulk insert
/// or sibling rebalancing.
pub fn generate_n_keys(n: usize, device_id: &str) -> Vec<String> {
    if n == 0 {
        return Vec::new();
    }
    let jitter = device_jitter(device_id);
    if n == 1 {
        return vec![key_between(None, None, device_id)];
    }

    // Choose minimal prefix width `w` (using digits 1..=60 -> 60^w slots) so keys remain compact and evenly spread.
    // For n <= 50: w = 1 (len = 3); n <= 3500: w = 2 (len = 4); n <= 200_000: w = 3 (len = 5); else w = 4.
    let width: u32 = if n <= 50 {
        1
    } else if n <= 3500 {
        2
    } else if n <= 200_000 {
        3
    } else {
        4
    };

    let base: u64 = 60;
    let total_space: u64 = base.pow(width);
    let step = (total_space as f64) / ((n + 1) as f64);

    let mut keys = Vec::with_capacity(n);
    let mut last_val: u64 = 0;

    for idx in 1..=n {
        let mut val = ((idx as f64) * step).floor() as u64;
        if val <= last_val {
            val = last_val + 1;
        }
        if val >= total_space {
            val = total_space - 1;
        }
        last_val = val;

        let mut digits = vec![0usize; width as usize];
        let mut rem = val;
        for pos in (0..width as usize).rev() {
            // Map 0..60 -> 1..=60 so neither leading nor trailing '0' occurs
            digits[pos] = (rem % base) as usize + 1;
            rem /= base;
        }

        let mut key = String::with_capacity(width as usize + 2);
        for d in digits {
            key.push(digit_to_char(d));
        }
        push_jitter(&mut key, jitter);
        keys.push(key);
    }

    keys
}
