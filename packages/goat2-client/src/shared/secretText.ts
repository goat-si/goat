// Parity-Pair: crates/goat2-client-core/src/diagnostics/redactor.rs
// Takes secrets out of text before a client shows a shortened copy of it: private keys, credential headers, Bearer, DPoP
// and Basic values, credentials in links, JWTs, values of secret-named keys, and tokens with a known prefix.
// Where the end of a value is unclear, the rest of the text goes too.

const REDACTED = "[REDACTED]";
const MAX_CHARS = 64 * 1024;

const KEY_BLOCK_START = /-----BEGIN ([^-]*)-----/gi;
const KEY_BLOCK_END = /-----END [^-]*-----/gi;
const HEADER = /(^|[^\w-])(proxy-authorization|authorization|set-cookie|cookie|dpop|x-api-key|x-auth-token):[^\r\n]*/gi;
const AUTH_SCHEME = /(^|\W)((?:bearer|dpop|basic)[\t\n\f\r ]+)(?:\[REDACTED\]|[^\t\n\f\r "',;)\]}<>]+)/gi;
const LINK = /(^|[^\w.+-])((?:https?|wss?|s?ftp|ssh|postgres(?:ql)?|mysql|mongodb(?:\+srv)?|rediss?|amqps?|goat2(?:-native(?:-dev)?)?):\/\/[^\t\n\f\r "<>{]+|goat2-approve:[^\t\n\f\r "<>{]+)/gi;
const LINK_PARAMETER = /([?#&])([^=?&#]*)=([^&#]*)/g;
const JWT_RUN = /[\w.-]+/g;
const JWT = /^eyJ[\w-]+\.[\w-]{4,}\.[\w-]{4,}(?=\.*$)/;
const KNOWN_PREFIX =
  /(^|\W)(?:github_pat_|sk-|gh[oprsu]_|glpat-|g2h_|goat_mcp_|pen1:|xox[abprs]-|xapp-|A[KS]IA|AIza|gsk_|xai-|tskey-|[rs]k_live_|whsec_)[^\t\n\f\r "',;)\]}<>]{6,}/g;
/** Prefixes that also start ordinary names, such as npm_config_registry, with the length a key has at least. */
const LONG_PREFIX = /(^|\W)(?:npm_|hf_|ya29\.|lin_api_|sk_test_)[^\t\n\f\r "',;)\]}<>]{20,}/g;
/** A name, with the quotes or Markdown around it, and what separates it from a value. */
const KEY = /(^|[^\w-])(?:"((?:[^"\\]|\\.){0,200})"|([\w-]+)['\x60*]*)([\t\n\f\r ]*[:=]\**[\t\n\f\r ]*|[\t\n\f\r ]+)/g;
const VALUE =
  /\[REDACTED\]|"(?:[^"\\]|\\[\s\S])*(?:"|$)|'(?:[^'\\]|\\[\s\S])*(?:'|$)|(?:\\"|[[{])[\s\S]*|[^\t\n\f\r "',;)\]}<>]+/y;

const SECRET_KEYS: ReadonlySet<string> = new Set(["auth", "key", "pass", "pwd", "pen", "code", "session", "sig", "signature"]);
const SECRET_KEY_PART =
  /token|secret|passphrase|password|passwd|api[_-]?key|authorization|cookie|dpop|private[_-]?key|credential|handoff|room[_-]key|pen_key|pen_invite|session[_-]id|jwt/;

function isSecretKey(key: string): boolean {
  const lower = key.trim().toLowerCase();
  // STRIPE_KEY and DB_PASS too: a variable name in capitals.
  return SECRET_KEYS.has(lower) || SECRET_KEY_PART.test(lower) || /^[^a-z]*_(?:KEY|PASS|PWD)$/.test(key);
}

/**
 * Whether what follows a name gives it a value. "code:12" and "host:8080" do not: without a space after the colon only a
 * name that always means a secret does. "--password x" does.
 */
function givesValue(key: string, separator: string, next: string): boolean {
  if (separator.includes("=") || /:\**\s/.test(separator)) return true;
  if (separator.includes(":")) return /passw|passphrase|pwd|secret|token|api[_-]?key/i.test(key);
  return key.startsWith("--") && next !== "-";
}

/** A JSON name with its escapes read, so "tok\u0065n" is one too. */
function plainName(written: string): string {
  try {
    return String(JSON.parse('"' + written + '"'));
  } catch {
    return written;
  }
}

function decoded(part: string): string {
  try {
    return decodeURIComponent(part);
  } catch {
    return part;
  }
}

function redactLink(written: string): string {
  let end = written.length;
  while (end > 0 && ",.;)}'".includes(written.charAt(end - 1))) end -= 1;
  const link = written.slice(0, end);
  const rest = written.slice(end);
  if (/^goat2-approve:/i.test(link)) return "goat2-approve:" + REDACTED + rest;
  return (
    link
      .replace(/^([^:]+:\/\/)[^/?#]*@/, "$1" + REDACTED + "@")
      .replace(LINK_PARAMETER, (whole: string, mark: string, key: string, value: string) => {
        const plain = decoded(value);
        const holdsLink = plain.includes("://") && /[@?#]|%40|%3f|%23/i.test(plain);
        return isSecretKey(key) || isSecretKey(decoded(key)) || holdsLink ? mark + key + "=" + REDACTED : whole;
      }) + rest
  );
}

/** One pass: a key block without an end takes the rest of the text. */
function redactPrivateKeys(text: string): string {
  const parts: string[] = [];
  let from = 0;
  KEY_BLOCK_START.lastIndex = 0;
  for (let start = KEY_BLOCK_START.exec(text); start !== null; start = KEY_BLOCK_START.exec(text)) {
    if (!/private key/i.test(start[1] ?? "")) continue;
    parts.push(text.slice(from, start.index), REDACTED);
    KEY_BLOCK_END.lastIndex = KEY_BLOCK_START.lastIndex;
    if (KEY_BLOCK_END.exec(text) === null) return parts.join("");
    from = KEY_BLOCK_END.lastIndex;
    KEY_BLOCK_START.lastIndex = from;
  }
  parts.push(text.slice(from));
  return parts.join("");
}

function redactKeyedValues(text: string): string {
  const parts: string[] = [];
  let from = 0;
  KEY.lastIndex = 0;
  for (let match = KEY.exec(text); match !== null; match = KEY.exec(text)) {
    const valueAt = KEY.lastIndex;
    const quoted = match[2] !== undefined;
    const key = match[2] ?? match[3] ?? "";
    const separator = match[4] ?? "";
    // The value of an ordinary key can hold a secret of its own: go on right behind the key.
    KEY.lastIndex = match.index + (match[1] ?? "").length + key.length + (quoted ? 2 : 0);
    if (quoted ? !/[:=]/.test(separator) || !isSecretKey(plainName(key)) : !isSecretKey(key) || !givesValue(key, separator, text.charAt(valueAt))) continue;
    VALUE.lastIndex = valueAt;
    const value = VALUE.exec(text)?.[0];
    if (value === undefined || (quoted && /^(?:null|true|false)$/.test(value))) continue;
    const quote = /^(?:\\"|["'])/.exec(value)?.[0] ?? (quoted ? '"' : "");
    parts.push(text.slice(from, valueAt), quote, REDACTED, quote);
    from = valueAt + value.length;
    KEY.lastIndex = from;
  }
  parts.push(text.slice(from));
  return parts.join("");
}

/** The text with every recognized secret replaced by "[REDACTED]". Redact before cutting: a cut token can escape the rules. */
export function redactSecretText(text: string): string {
  const cleaned = redactPrivateKeys(text.slice(0, MAX_CHARS))
    .replace(HEADER, "$1$2: " + REDACTED)
    .replace(AUTH_SCHEME, "$1$2" + REDACTED)
    .replace(LINK, (_whole, before: string, link: string) => before + redactLink(link))
    .replace(JWT_RUN, (run) => run.replace(JWT, REDACTED));
  return redactKeyedValues(cleaned).replace(KNOWN_PREFIX, "$1" + REDACTED).replace(LONG_PREFIX, "$1" + REDACTED);
}
