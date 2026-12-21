// Pure early-access invite code normalization and validation helpers.
// Kept decoupled from EarlyAccessRedeemCard.tsx so auth surfaces do not pull the Settings card into the entry bundle.

const EARLY_ACCESS_CODE_RE = /^GOAT-[A-Z0-9]{4}-[A-Z0-9]{4}$/;
const UNICODE_DASH_RE = /[\u2010-\u2015\u2212\uFE58\uFE63\uFF0D]/gu;
const EMBEDDED_EARLY_ACCESS_RE = /GOAT[-\s]*([A-Z0-9]{4})[-\s]*([A-Z0-9]{4})/;

export function normalizeEarlyAccessCode(raw: string): string {
  const cleaned = raw.replace(UNICODE_DASH_RE, "-").trim().toUpperCase();
  const embedded = EMBEDDED_EARLY_ACCESS_RE.exec(cleaned);
  if (embedded) return `GOAT-${embedded[1]}-${embedded[2]}`;
  return cleaned;
}

export function isValidEarlyAccessCode(raw: string): boolean {
  return EARLY_ACCESS_CODE_RE.test(normalizeEarlyAccessCode(raw));
}

export function formatEarlyAccessInputChange(raw: string): string {
  const bounded = raw.slice(0, 256);
  const normalized = normalizeEarlyAccessCode(bounded);
  return EARLY_ACCESS_CODE_RE.test(normalized) ? normalized : bounded;
}
