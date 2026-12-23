/**
 * Finds API keys and secret `.env` values in pasted text.
 *
 * Written as a character scanner with no regular expressions: every loop moves an index forward and
 * never back, so the cost grows linearly with the paste, whatever the text looks like.
 */

export type PastedSecretKind =
  | "anthropic"
  | "openrouter"
  | "openai"
  | "github"
  | "google"
  | "slack"
  | "stripe"
  | "aws"
  | "groq"
  | "xai"
  | "npm"
  | "huggingface"
  | "sendgrid"
  | "linear"
  | "env";

export interface PastedSecretSpan {
  readonly start: number;
  readonly end: number;
  readonly kind: PastedSecretKind;
  /** The variable name from `NAME=value`, when it is safe to show. */
  readonly envName?: string;
  /** A name that never contains any part of the value. */
  readonly suggestedName: string;
}

export interface PastedSecretScan {
  readonly secrets: ReadonlyArray<PastedSecretSpan>;
  /** Values the text itself marks as public (`NEXT_PUBLIC_...`), so callers can leave them alone. */
  readonly publicValues: ReadonlyArray<{ readonly start: number; readonly end: number }>;
}

/** Counts visited characters so a test can prove linear cost without a clock. */
export interface PastedSecretScanStats {
  visited: number;
}

interface PrefixRule {
  readonly prefix: string;
  readonly kind: PastedSecretKind;
  readonly name: string;
  /** Characters needed after the prefix. */
  readonly minBody: number;
  /** `AQ.` and `SG.` keys contain dots; the others end at one. */
  readonly dotted?: boolean;
  /** AWS key ids have a fixed length and only capitals and digits. */
  readonly exactUpperBody?: number;
}

// Longer prefixes come before the shorter ones they start with.
const PREFIX_RULES: ReadonlyArray<PrefixRule> = [
  { prefix: "sk-ant-", kind: "anthropic", name: "ANTHROPIC_API_KEY", minBody: 16 },
  { prefix: "sk-or-", kind: "openrouter", name: "OPENROUTER_API_KEY", minBody: 16 },
  { prefix: "sk-", kind: "openai", name: "OPENAI_API_KEY", minBody: 20 },
  { prefix: "github_pat_", kind: "github", name: "GITHUB_TOKEN", minBody: 20 },
  { prefix: "ghp_", kind: "github", name: "GITHUB_TOKEN", minBody: 20 },
  { prefix: "gho_", kind: "github", name: "GITHUB_TOKEN", minBody: 20 },
  { prefix: "ghu_", kind: "github", name: "GITHUB_TOKEN", minBody: 20 },
  { prefix: "ghs_", kind: "github", name: "GITHUB_TOKEN", minBody: 20 },
  { prefix: "ghr_", kind: "github", name: "GITHUB_TOKEN", minBody: 20 },
  { prefix: "AIza", kind: "google", name: "GOOGLE_API_KEY", minBody: 30 },
  { prefix: "AQ.", kind: "google", name: "GOOGLE_API_KEY", minBody: 20, dotted: true },
  { prefix: "xoxb-", kind: "slack", name: "SLACK_BOT_TOKEN", minBody: 16 },
  { prefix: "xoxp-", kind: "slack", name: "SLACK_USER_TOKEN", minBody: 16 },
  { prefix: "xoxa-", kind: "slack", name: "SLACK_TOKEN", minBody: 16 },
  { prefix: "xoxr-", kind: "slack", name: "SLACK_TOKEN", minBody: 16 },
  { prefix: "xoxs-", kind: "slack", name: "SLACK_TOKEN", minBody: 16 },
  { prefix: "xapp-", kind: "slack", name: "SLACK_APP_TOKEN", minBody: 16 },
  { prefix: "sk_live_", kind: "stripe", name: "STRIPE_SECRET_KEY", minBody: 16 },
  { prefix: "sk_test_", kind: "stripe", name: "STRIPE_SECRET_KEY", minBody: 16 },
  { prefix: "rk_live_", kind: "stripe", name: "STRIPE_RESTRICTED_KEY", minBody: 16 },
  { prefix: "rk_test_", kind: "stripe", name: "STRIPE_RESTRICTED_KEY", minBody: 16 },
  { prefix: "whsec_", kind: "stripe", name: "STRIPE_WEBHOOK_SECRET", minBody: 16 },
  { prefix: "AKIA", kind: "aws", name: "AWS_ACCESS_KEY_ID", minBody: 16, exactUpperBody: 16 },
  { prefix: "ASIA", kind: "aws", name: "AWS_ACCESS_KEY_ID", minBody: 16, exactUpperBody: 16 },
  { prefix: "gsk_", kind: "groq", name: "GROQ_API_KEY", minBody: 20 },
  { prefix: "xai-", kind: "xai", name: "XAI_API_KEY", minBody: 20 },
  { prefix: "npm_", kind: "npm", name: "NPM_TOKEN", minBody: 30 },
  { prefix: "hf_", kind: "huggingface", name: "HF_TOKEN", minBody: 20 },
  { prefix: "SG.", kind: "sendgrid", name: "SENDGRID_API_KEY", minBody: 30, dotted: true },
  { prefix: "lin_api_", kind: "linear", name: "LINEAR_API_KEY", minBody: 20 },
];

const PUBLIC_NAME_PREFIXES: ReadonlyArray<string> = [
  "VITE_",
  "NEXT_PUBLIC_",
  "PUBLIC_",
  "REACT_APP_",
  "EXPO_PUBLIC_",
  "NUXT_PUBLIC_",
  "GATSBY_",
];

const SECRET_NAME_WORDS: ReadonlySet<string> = new Set([
  "KEY",
  "APIKEY",
  "TOKEN",
  "SECRET",
  "PASSWORD",
  "PASSWD",
  "PASSPHRASE",
  "CREDENTIAL",
  "CREDENTIALS",
  "PRIVATE",
]);

/** Values that point at a secret or stand in for one. */
const REFERENCE_VALUE_PREFIXES: ReadonlyArray<string> = [
  "${",
  "$(",
  "<",
  "{{",
  "[secret:",
  "vault:",
  "op://",
  "aws://",
  "***",
];

const MIN_ENV_VALUE_LENGTH = 6;
const MAX_ENV_NAME_LENGTH = 128;

function isDigit(code: number): boolean {
  return code >= 48 && code <= 57;
}

function isUpper(code: number): boolean {
  return code >= 65 && code <= 90;
}

function isNameChar(code: number): boolean {
  return isDigit(code) || isUpper(code) || (code >= 97 && code <= 122) || code === 95;
}

/** Name characters, `-` and `.`. */
function isTokenChar(code: number): boolean {
  return isNameChar(code) || code === 45 || code === 46;
}

function isBlank(code: number): boolean {
  return code === 32 || code === 9;
}

function isLineEnd(code: number): boolean {
  return code === 10 || code === 13;
}

function matchPrefix(text: string, start: number, end: number): PrefixRule | null {
  for (const rule of PREFIX_RULES) {
    if (end - start >= rule.prefix.length + rule.minBody && text.startsWith(rule.prefix, start)) {
      return rule;
    }
  }
  return null;
}

/** The end of the key that starts at `start` inside the run `[start, end)`, or -1. */
function keyEnd(text: string, start: number, end: number, rule: PrefixRule): number {
  const bodyStart = start + rule.prefix.length;
  let index = bodyStart;
  while (index < end) {
    const code = text.charCodeAt(index);
    if (rule.exactUpperBody !== undefined ? !(isUpper(code) || isDigit(code)) : code === 46 && !rule.dotted) {
      break;
    }
    index += 1;
  }
  if (rule.exactUpperBody !== undefined) {
    const endsHere = index === end || text.charCodeAt(index) === 46;
    return index - bodyStart === rule.exactUpperBody && endsHere ? index : -1;
  }
  // A full stop at the end of a sentence is not part of the key.
  while (index > bodyStart && text.charCodeAt(index - 1) === 46) index -= 1;
  if (index - bodyStart < rule.minBody || !looksRandom(text, bodyStart, index)) return -1;
  return index;
}

/** Real keys mix in digits or capitals. Names in code such as "sk-fading-circle-outer" do not. */
export function looksRandom(text: string, start: number, end: number): boolean {
  for (let index = start; index < end; index += 1) {
    const code = text.charCodeAt(index);
    if (isDigit(code) || isUpper(code)) return true;
  }
  return false;
}

/** True when the text is itself shaped like a provider key, so it must never be shown as a name. */
export function isKeyShaped(text: string): boolean {
  const rule = matchPrefix(text, 0, text.length);
  return rule !== null && keyEnd(text, 0, text.length, rule) !== -1;
}

function isPublicName(name: string): boolean {
  return PUBLIC_NAME_PREFIXES.some((prefix) => name.startsWith(prefix));
}

function isSecretName(name: string): boolean {
  return name
    .toUpperCase()
    .split("_")
    .some((word) => SECRET_NAME_WORDS.has(word));
}

function isReferenceValue(text: string, start: number, end: number): boolean {
  if (REFERENCE_VALUE_PREFIXES.some((prefix) => text.startsWith(prefix, start))) return true;
  // $OTHER_NAME points at a variable. $ecretP4ss is a password.
  return text.charCodeAt(start) === 36 && isConventionalName(text.slice(start + 1, end));
}

/** NAME_LIKE_THIS, the way environment variables are written. */
function isConventionalName(name: string): boolean {
  let letters = 0;
  for (let index = 0; index < name.length; index += 1) {
    const code = name.charCodeAt(index);
    if (isUpper(code)) letters += 1;
    else if (!isDigit(code) && code !== 95) return false;
  }
  return letters > 0;
}

/** Words that name a secret on their own. KEY and TOKEN are also common in code. */
const PHRASE_NAME_WORDS: ReadonlyArray<string> = ["PASSWORD", "PASSWD", "PASSPHRASE", "SECRET"];
const CODE_ENDINGS: ReadonlySet<string> = new Set("(){}[];,");

function hasDigit(text: string): boolean {
  return Array.from(text).some((char) => isDigit(char.charCodeAt(0)));
}

/** True for "items.map((x)", "(x)", "getPassword();", "next;" and "=>". A password with punctuation is none of these. */
function hasCodeShape(value: string): boolean {
  if (value.includes("=>")) return true;
  if (!CODE_ENDINGS.has(value.slice(-1))) return false;
  const call = value.indexOf("(");
  return !hasDigit(call === -1 ? value : value.slice(0, call));
}

/**
 * True for a line of code such as "key = items.map((x) => x.id)" or "SORT_KEY=created_at". `spaced` means there are
 * spaces around the "=", as in code and never in an .env file.
 */
function looksLikeCode(name: string, value: string, spaced: boolean): boolean {
  if (!isConventionalName(name) && hasCodeShape(value)) return true;
  const upper = name.toUpperCase();
  if (!spaced && isConventionalName(name) && upper.includes("API_KEY")) return false;
  if (PHRASE_NAME_WORDS.some((word) => upper.includes(word))) return false;
  return !looksRandom(value, 0, value.length) && value.length < 24 && (value.includes("_") || value.includes("."));
}

interface EnvAssignment {
  readonly name: string;
  readonly nameStart: number;
  readonly nameEnd: number;
  readonly valueStart: number;
  readonly valueEnd: number;
  readonly quoted: boolean;
}

/** Reads `export NAME = "value"` from one line. The value excludes its quotes. */
function readEnvAssignment(text: string, lineStart: number, lineEnd: number): EnvAssignment | null {
  let index = lineStart;
  while (index < lineEnd && isBlank(text.charCodeAt(index))) index += 1;
  if (text.startsWith("export", index) && isBlank(text.charCodeAt(index + 6))) {
    index += 6;
    while (index < lineEnd && isBlank(text.charCodeAt(index))) index += 1;
  }
  const nameStart = index;
  while (index < lineEnd && isNameChar(text.charCodeAt(index))) index += 1;
  const nameEnd = index;
  const length = nameEnd - nameStart;
  if (length === 0 || length > MAX_ENV_NAME_LENGTH || isDigit(text.charCodeAt(nameStart))) return null;
  while (index < lineEnd && isBlank(text.charCodeAt(index))) index += 1;
  if (index >= lineEnd || text.charCodeAt(index) !== 61) return null;
  index += 1;
  while (index < lineEnd && isBlank(text.charCodeAt(index))) index += 1;

  const name = text.slice(nameStart, nameEnd);
  const quote = text.charAt(index);
  if (quote === '"' || quote === "'" || quote === "`") {
    const valueStart = index + 1;
    let close = valueStart;
    while (close < lineEnd && text.charAt(close) !== quote) close += 1;
    return { name, nameStart, nameEnd, valueStart, valueEnd: close, quoted: true };
  }
  const valueStart = index;
  // A pass phrase can hold spaces, so it runs to the end of the line or to a comment. Other values end at the first blank.
  const isPhrase = isConventionalName(name) && PHRASE_NAME_WORDS.some((word) => name.includes(word));
  while (index < lineEnd) {
    if (isBlank(text.charCodeAt(index)) && (!isPhrase || text.charAt(index + 1) === "#")) break;
    index += 1;
  }
  while (index > valueStart && isBlank(text.charCodeAt(index - 1))) index -= 1;
  return { name, nameStart, nameEnd, valueStart, valueEnd: index, quoted: false };
}

function scanTokens(text: string, into: PastedSecretSpan[], stats?: PastedSecretScanStats): void {
  let index = 0;
  while (index < text.length) {
    if (!isTokenChar(text.charCodeAt(index))) {
      index += 1;
      if (stats) stats.visited += 1;
      continue;
    }
    const start = index;
    while (index < text.length && isTokenChar(text.charCodeAt(index))) index += 1;
    if (stats) stats.visited += (index - start) * 2;
    const rule = matchPrefix(text, start, index);
    if (rule === null) continue;
    const end = keyEnd(text, start, index, rule);
    if (end !== -1) into.push({ start, end, kind: rule.kind, suggestedName: rule.name });
  }
}

/** Scans the whole text once for keys and once, line by line, for `.env` assignments. */
export function scanPastedSecrets(text: string, stats?: PastedSecretScanStats): PastedSecretScan {
  const tokens: PastedSecretSpan[] = [];
  scanTokens(text, tokens, stats);

  const secrets: PastedSecretSpan[] = [];
  const publicValues: Array<{ start: number; end: number }> = [];
  let tokenIndex = 0;
  let lineStart = 0;
  while (lineStart <= text.length) {
    let lineEnd = lineStart;
    while (lineEnd < text.length && !isLineEnd(text.charCodeAt(lineEnd))) lineEnd += 1;
    if (stats) stats.visited += (lineEnd - lineStart + 1) * 2;

    const lineTokens: PastedSecretSpan[] = [];
    for (let token = tokens[tokenIndex]; token && token.start < lineEnd; token = tokens[tokenIndex]) {
      lineTokens.push(token);
      tokenIndex += 1;
    }

    const assignment = readEnvAssignment(text, lineStart, lineEnd);
    if (assignment === null || assignment.valueEnd <= assignment.valueStart) {
      secrets.push(...lineTokens);
    } else {
      const { name, valueStart, valueEnd } = assignment;
      const isPublic = isPublicName(name);
      const nameIsSafe = !isKeyShaped(name);
      const inValue = lineTokens.filter((token) => token.start >= valueStart && token.end <= valueEnd);
      if (isPublic) publicValues.push({ start: valueStart, end: valueEnd });
      const wantsWholeValue =
        inValue.length === 0 &&
        !isPublic &&
        nameIsSafe &&
        isSecretName(name) &&
        valueEnd - valueStart >= MIN_ENV_VALUE_LENGTH &&
        !isReferenceValue(text, valueStart, valueEnd) &&
        (assignment.quoted || !looksLikeCode(name, text.slice(valueStart, valueEnd), valueStart - assignment.nameEnd > 1));
      for (const token of lineTokens) {
        const isWholeValue = token.start === valueStart && token.end === valueEnd;
        // A Google browser key is meant to be public. Any other provider key here is a mistake worth catching.
        if (isWholeValue && isPublic && token.kind === "google") continue;
        secrets.push(
          isWholeValue && nameIsSafe ? { ...token, envName: name, suggestedName: name } : token,
        );
      }
      if (wantsWholeValue) {
        secrets.push({ start: valueStart, end: valueEnd, kind: "env", envName: name, suggestedName: name });
      }
    }
    lineStart = lineEnd + 1;
  }
  secrets.sort((a, b) => a.start - b.start);
  return { secrets, publicValues };
}

export function detectPastedSecrets(text: string): ReadonlyArray<PastedSecretSpan> {
  return scanPastedSecrets(text).secrets;
}

/** Cheap test for text worth a full scan: a known prefix, or an assignment to a secret-looking name. */
export function mayContainPastedSecret(text: string): boolean {
  if (PREFIX_RULES.some((rule) => text.includes(rule.prefix))) return true;
  if (!text.includes("=")) return false;
  const upper = text.toUpperCase();
  for (const word of SECRET_NAME_WORDS) if (upper.includes(word)) return true;
  return false;
}

/**
 * The first secret in `NAME=value` or a bare key, for a dialog that fills its two fields from one paste.
 * Returns null when the text is not a single secret.
 */
export function readSingleSecretPaste(
  text: string,
): { readonly name: string; readonly value: string } | null {
  const trimmed = text.trim();
  const secrets = detectPastedSecrets(trimmed);
  const only = secrets.length === 1 ? secrets[0] : undefined;
  if (only) return { name: only.suggestedName, value: trimmed.slice(only.start, only.end) };
  if (secrets.length > 1 || trimmed.includes("\n")) return null;
  const assignment = readEnvAssignment(trimmed, 0, trimmed.length);
  if (assignment === null || assignment.valueEnd <= assignment.valueStart) return null;
  // Base64 and Base32 can end in "=" and a password can hold one. Only a NAME_LIKE_THIS may become the name the agent
  // sees, and one without an underscore must also be a word that names a secret.
  const { name, valueStart, valueEnd } = assignment;
  if (!isConventionalName(name) || isKeyShaped(name)) return null;
  if (!name.includes("_") && !isSecretName(name)) return null;
  if (Array.from(trimmed.slice(valueStart, valueEnd)).every((char) => char === "=")) return null;
  if (isReferenceValue(trimmed, assignment.valueStart, assignment.valueEnd)) return null;
  return {
    name: assignment.name,
    value: trimmed.slice(assignment.valueStart, assignment.valueEnd),
  };
}
