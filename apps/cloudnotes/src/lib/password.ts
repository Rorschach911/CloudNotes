// Match cn_core::validate_password by Unicode code point, including ASCII symbol keys.
export const passwordRule = "密码至少 12 个字符，包含大写字母、小写字母、数字、标点中的至少三类。";

export function passwordClasses(value: string) {
  return {
    minLength: [...value].length >= 12,
    hasUpper: /\p{Lu}/u.test(value),
    hasLower: /\p{Ll}/u.test(value),
    hasNumber: /\p{Nd}/u.test(value),
    hasSymbol: /[\p{P}\x21-\x2f\x3a-\x40\x5b-\x60\x7b-\x7e]/u.test(value),
  };
}

export function validPassword(value: string): boolean {
  const { minLength, ...classes } = passwordClasses(value);
  return minLength && Object.values(classes).filter(Boolean).length >= 3;
}

export function validPin(value: string): boolean {
  return /^\d{6}$/.test(value);
}

// Accept both the numbered legacy printout and a space-separated list.
export function recoveryWords(value: string) {
  return value.trim().split(/[\s,，、]+/)
    .map((word) => word.replace(/^\d+\.?/, "").toLowerCase())
    .filter(Boolean);
}
