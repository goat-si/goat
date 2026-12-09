// Pure, Hermes-safe secret redaction for onboarding diagnostics and non-secret draft persistence.
// Covers credentials, auth headers, JWTs, pairing URIs, URL query/fragment secrets, proxy creds,
// Tailscale keys/tailnet IDs, labeled verification codes, 32+ hex tokens, and local OS usernames.

const REDACTED = "[REDACTED]";
const MAX_DIAGNOSTIC_INPUT_CHARS = 8_192;
const MAX_DRAFT_FIELD_CHARS = 120;

const PEM_BLOCK_RE =
  /-----BEGIN [A-Z0-9 ]{0,48}PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z0-9 ]{0,48}PRIVATE KEY-----|$)/gi;

const AUTH_HEADER_RE =
  /(\b(?:authorization|proxy-authorization)\s*:\s*(?:(?:bearer|basic|dpop|token|apikey|api-key|digest)\s+)?)[^\r\n'",;]+/gi;

const NAMED_HEADER_RE =
  /(\b(?:x-api-key|x-auth-token|x-goat-token|cookie|set-cookie)\s*:\s*)[^\r\n]+/gi;

const BEARER_SCHEME_RE = /(\b(?:bearer|basic|dpop)\s+)[A-Za-z0-9._~+/=-]{8,}/gi;

const PROXY_USERINFO_RE = /(\b(?:https?|wss?):\/\/)[^:@/\s]+:[^@/\s]+@/gi;

const PAIRING_URI_RE = /(\b[a-z][a-z0-9+.-]{1,20}:\/\/pair\?)[^\s"'<>]+/gi;

const URL_SECRET_PARAM_RE =
  /([?&;#](?:access[_-]?token|id[_-]?token|refresh[_-]?token|host[_-]?token|ui[_-]?token|token|secret|client[_-]?secret|invite[_-]?secret|code|key|api[_-]?key|apikey|password|passwd|invite|invite[_-]?code|pairing|pairing[_-]?code|pen|ticket|auth|jwt|signature|sig|session|handoff|handoff[_-]?code|sas[_-]?code|state)=)[^&#\s"'<>]+/gi;

const JSON_SECRET_FIELD_RE =
  /("(?:token|access[_-]?token|id[_-]?token|refresh[_-]?token|host[_-]?token|ui[_-]?token|secret|client[_-]?secret|invite[_-]?secret|api[_-]?key|apikey|password|passwd|authorization|cookie|ticket|pairing[_-]?code|sas[_-]?code|handoff[_-]?code|invite[_-]?code|verification[_-]?code|device[_-]?code|user[_-]?code|otp[_-]?code)"\s*:\s*")[^"]*(")/gi;

const KV_SECRET_FIELD_RE =
  /(\b(?:token|access[_-]?token|id[_-]?token|refresh[_-]?token|host[_-]?token|ui[_-]?token|secret|client[_-]?secret|invite[_-]?secret|api[_-]?key|apikey|password|passwd|ticket|pairing[_-]?code|sas[_-]?code|handoff[_-]?code|invite[_-]?code|verification[_-]?code|device[_-]?code|user[_-]?code|otp[_-]?code)\s*[:=]\s*["']?)[A-Za-z0-9._~+/=-]{4,128}(["']?)/gi;

const LABELED_SPACED_CODE_RE =
  /(\b(?:pairing|sas|handoff|invite|device|user|verification|otp)[-_ ]?code\s*[:=]\s*["']?)(?:\d{3}[ -]\d{3}|[A-Z0-9]{2,8}(?:-[A-Z0-9]{2,8}){1,3}|[A-Za-z0-9._~+/=-]{4,64})(["']?)/gi;

const JWT_RE = /\beyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\b/g;

const KNOWN_KEY_PREFIX_RE =
  /\b(?:sk-(?:ant-|proj-)?[A-Za-z0-9_-]{12,}|gh[pousr]_[A-Za-z0-9_]{12,}|github_pat_[A-Za-z0-9_]{12,}|glpat-[A-Za-z0-9_-]{12,}|xox[baprs]-[A-Za-z0-9-]{12,}|AIza[0-9A-Za-z_-]{20,}|ya29\.[0-9A-Za-z_-]{16,}|(?:AKIA|ASIA)[0-9A-Z]{16}|goat_mcp_[A-Za-z0-9_-]{10,}|g2s1\.[A-Za-z0-9._-]{10,}|tskey-(?:auth|api|client|ephemeral)-[A-Za-z0-9_-]{10,})\b/g;

const TAILNET_HOST_RE = /\b([a-z0-9-]+)\.tail[a-z0-9-]+\.ts\.net\b/gi;

const UNIX_HOME_PATH_RE = /(\/(?:Users|home)\/)[^/\s"'<>]+/g;
const WIN_HOME_PATH_RE = /([A-Za-z]:\\Users\\)[^\\\s"'<>]+/gi;
const WIN_ESCAPED_HOME_PATH_RE = /([A-Za-z]:\\\\Users\\\\)[^\\\s"'<>]+/gi;
const WIN_SLASH_HOME_PATH_RE = /([A-Za-z]:\/Users\/)[^/\s"'<>]+/gi;

// Bare 32+ hex token (preserves standard UUIDs with dashes and short error/commit codes).
const BARE_HEX_SECRET_RE = /(^|[^0-9a-fA-F-])[0-9a-fA-F]{32,}(?=$|[^0-9a-fA-F-])/g;

function clampInput(text: string, maxChars: number): string {
  if (text.length <= maxChars) return text;
  return `${text.slice(0, maxChars)}… [truncated]`;
}

/** Redacts credentials, tokens, pairing payloads, tailnet IDs, and local OS usernames from diagnostic text. */
export function redactOnboardingDiagnosticText(raw: string): string {
  if (!raw) return "";
  let text = clampInput(raw, MAX_DIAGNOSTIC_INPUT_CHARS);
  text = text.replace(PEM_BLOCK_RE, REDACTED);
  text = text.replace(AUTH_HEADER_RE, `$1${REDACTED}`);
  text = text.replace(NAMED_HEADER_RE, `$1${REDACTED}`);
  text = text.replace(PROXY_USERINFO_RE, `$1${REDACTED}@`);
  text = text.replace(PAIRING_URI_RE, `$1${REDACTED}`);
  text = text.replace(URL_SECRET_PARAM_RE, `$1${REDACTED}`);
  text = text.replace(JSON_SECRET_FIELD_RE, `$1${REDACTED}$2`);
  text = text.replace(LABELED_SPACED_CODE_RE, `$1${REDACTED}$2`);
  text = text.replace(KV_SECRET_FIELD_RE, `$1${REDACTED}$2`);
  text = text.replace(JWT_RE, REDACTED);
  text = text.replace(KNOWN_KEY_PREFIX_RE, REDACTED);
  text = text.replace(BEARER_SCHEME_RE, `$1${REDACTED}`);
  text = text.replace(TAILNET_HOST_RE, "$1.[tailnet].ts.net");
  text = text.replace(UNIX_HOME_PATH_RE, "$1[user]");
  text = text.replace(WIN_ESCAPED_HOME_PATH_RE, "$1[user]");
  text = text.replace(WIN_HOME_PATH_RE, "$1[user]");
  text = text.replace(WIN_SLASH_HOME_PATH_RE, "$1[user]");
  text = text.replace(BARE_HEX_SECRET_RE, `$1${REDACTED}`);
  return text;
}

/** Redacts and bounds non-secret draft text before persisting to local storage or mobile preferences. */
export function sanitizeOnboardingDraftText(raw: string): string | undefined {
  const cleaned = redactOnboardingDiagnosticText(raw)
    .replace(/[?#][\s\S]*$/, "")
    .replace(/[\r\n\t]+/g, " ")
    .trim();
  if (!cleaned) return undefined;
  return cleaned.length > MAX_DRAFT_FIELD_CHARS ? cleaned.slice(0, MAX_DRAFT_FIELD_CHARS) : cleaned;
}
