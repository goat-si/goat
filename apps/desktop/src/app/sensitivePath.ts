// The path guard desktopDataDir.ts runs before anything is written. It is app code, part of the boot chunk, so a missing or
// broken @goat2/secret-redaction package can neither stop main.ts before it shows a dialog (#5639) nor switch the guard off.
const SENSITIVE_FILE_NAMES = new Set([
  ".enpassdb",
  ".keychain-db",
  ".macaroon",
  ".psafe3",
  "1password-credentials",
  ".sops.yaml",
]);

const SENSITIVE_FILE_SUFFIXES = ["-firebase-adminsdk-", "-recovery-codes"] as const;
const INVISIBLE_OR_BIDI = /[\u200B-\u200F\u202A-\u202E\u2066-\u2069\uFEFF]/u;

function isSensitivePathSegment(segment: string): boolean {
  const normalized = segment.replace(/[. ]+$/u, "").toLowerCase();
  return [...SENSITIVE_FILE_NAMES].some((name) => normalized === name || (name.startsWith(".") && normalized.endsWith(name)))
    || SENSITIVE_FILE_SUFFIXES.some((suffix) => normalized.includes(suffix));
}

function hasInvisibleOrBidiPathControl(path: string): boolean {
  return INVISIBLE_OR_BIDI.test(path);
}

export function isSensitiveCredentialPath(path: string): boolean {
  if (hasInvisibleOrBidiPathControl(path)) return true;
  return path.replaceAll("\\", "/").split("/").some(isSensitivePathSegment);
}
