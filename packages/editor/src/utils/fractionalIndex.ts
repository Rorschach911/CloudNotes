/**
 * Base62 fractional indexing helpers compatible with lexicographical ASCII sorting
 * (`ORDER BY order_key ASC` in SQLite).
 *
 * Alphabet order in ASCII: '0'-'9' (48-57) < 'A'-'Z' (65-90) < 'a'-'z' (97-122).
 */

export const BASE62_DIGITS =
  "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

const BASE = BASE62_DIGITS.length; // 62
const MID_INDEX = Math.floor(BASE / 2); // 31 -> 'V'

function digitValue(ch: string | undefined, fallback: number): number {
  if (!ch) return fallback;
  const idx = BASE62_DIGITS.indexOf(ch);
  return idx === -1 ? fallback : idx;
}

export function compareOrderKeys(a: string, b: string): number {
  if (a === b) return 0;
  return a < b ? -1 : 1;
}

/**
 * Generates a Base62 fractional key strictly between `prev` and `next` (lexicographically).
 * - If both are null/empty, returns `"V"` (midpoint).
 * - If `prev` is null, generates a key strictly less than `next`.
 * - If `next` is null, generates a key strictly greater than `prev`.
 */
export function generateOrderKeyBetween(
  prev: string | null | undefined,
  next: string | null | undefined,
): string {
  const a = prev ?? "";
  const b = next ?? "";

  if (!a && !b) {
    return BASE62_DIGITS[MID_INDEX];
  }

  // Only `next` given -> generate key strictly smaller than `next`
  if (!a && b) {
    let prefix = "";
    for (let i = 0; i < b.length; i++) {
      const bVal = digitValue(b[i], 0);
      if (bVal > 1) {
        return prefix + BASE62_DIGITS[Math.floor(bVal / 2)];
      }
      if (bVal === 1) {
        return prefix + BASE62_DIGITS[0] + BASE62_DIGITS[MID_INDEX];
      }
      prefix += BASE62_DIGITS[0];
    }
    return prefix + BASE62_DIGITS[0] + BASE62_DIGITS[MID_INDEX];
  }

  // Only `prev` given -> generate key strictly larger than `prev`
  if (a && !b) {
    let prefix = "";
    for (let i = 0; i < a.length; i++) {
      const aVal = digitValue(a[i], 0);
      if (aVal < BASE - 2) {
        return prefix + BASE62_DIGITS[Math.ceil((aVal + BASE - 1) / 2)];
      }
      if (aVal === BASE - 2) {
        return prefix + BASE62_DIGITS[BASE - 1];
      }
      prefix += BASE62_DIGITS[BASE - 1];
    }
    return prefix + BASE62_DIGITS[MID_INDEX];
  }

  // Both `a` and `b` given. Ensure a < b; if degenerate (a >= b), fall back after a.
  if (a >= b) {
    return a + BASE62_DIGITS[MID_INDEX];
  }

  let result = "";
  const maxLen = Math.max(a.length, b.length);
  for (let i = 0; i <= maxLen + 8; i++) {
    const aVal = i < a.length ? digitValue(a[i], 0) : 0;
    const bVal = i < b.length ? digitValue(b[i], BASE) : BASE;

    if (bVal - aVal > 1) {
      const mid = Math.floor((aVal + bVal) / 2);
      return result + BASE62_DIGITS[mid];
    }

    // Either aVal === bVal or bVal === aVal + 1.
    // Keep a's digit and continue into deeper precision.
    result += BASE62_DIGITS[aVal];

    if (bVal === aVal + 1) {
      // Now any suffix appended to `result` is strictly < `b`!
      // We just need a suffix strictly > `a.slice(i + 1)`.
      const restA = a.slice(i + 1);
      if (!restA) {
        return result + BASE62_DIGITS[MID_INDEX];
      }
      return result + generateOrderKeyBetween(restA, null);
    }
  }

  return a + BASE62_DIGITS[MID_INDEX];
}

/**
 * Generates `count` evenly spaced initial Base62 order keys.
 */
export function generateInitialOrderKeys(count: number): string[] {
  const keys: string[] = [];
  let prev: string | null = null;
  for (let i = 0; i < count; i++) {
    const key = generateOrderKeyBetween(prev, null);
    keys.push(key);
    prev = key;
  }
  return keys;
}
