import {
  isSensitiveField as isSharedSensitiveField,
  redactText as redactSharedText,
} from "@goat2/secret-redaction";
import {
  createDynamicSecretRedactor,
  mergeDynamicSecrets,
  type DynamicCookieEntry,
  type DynamicSecretRedactor,
  type DynamicSecretsSnapshot,
} from "./dynamicSecrets.ts";

export {
  createDynamicSecretRedactor,
  mergeDynamicSecrets,
  type DynamicCookieEntry,
  type DynamicSecretRedactor,
  type DynamicSecretsSnapshot,
};

export const OBSERVATION_VERSION = 1 as const;
export const LOGS_VERSION = 1 as const;
export const TRUNCATION_MARKER = "…[truncated]";
export const REDACTION_REPLACEMENT = "[REDACTED]";

export type TabNavPhase = "idle" | "loading" | "loaded" | "failed";

export interface AgentTabRef {
  readonly threadId: string;
  readonly tabId: string;
  readonly generation: number;
}

export interface ScreenTabReceipt {
  readonly kind: "dispatched" | "refused" | "unknown";
  readonly requestId: string;
}

export type ScreenTabOutcome =
  | {
      readonly kind: "ok";
      readonly tabRef?: AgentTabRef;
      readonly value?: unknown;
      readonly truncated?: boolean;
      readonly receipt?: ScreenTabReceipt;
    }
  | {
      readonly kind: "refused";
      readonly reason: string;
      readonly receipt?: ScreenTabReceipt;
    }
  | {
      readonly kind: "unknown";
      readonly reason: "lost_channel" | "not_in_ledger" | "epoch_changed";
    };

export type ScreenTabTarget =
  | {
      readonly kind: "ref";
      readonly elementRef: { readonly frameId?: string; readonly backendNodeId: number };
    }
  | { readonly kind: "selector"; readonly selector: string }
  | { readonly kind: "point"; readonly point: { readonly x: number; readonly y: number } };

export interface ScreenTabCondition {
  readonly text?: string;
  readonly urlIncludes?: string;
  readonly urlGlob?: string;
  readonly loadState?: TabNavPhase | "load" | "domContentLoaded" | "networkIdle";
  readonly target?: ScreenTabTarget;
  readonly enabled?: boolean;
  readonly checked?: boolean;
  readonly selected?: boolean;
  readonly state?: string;
}

export interface AgentTabSummary {
  readonly tabId: string;
  readonly url: string;
  readonly title: string;
  readonly loading: boolean;
  readonly canGoBack: boolean;
  readonly canGoForward: boolean;
  readonly controller: "agent" | "human" | "none";
  readonly navPhase: TabNavPhase;
  readonly surfaceGeneration: number;
  readonly kept: boolean;
  readonly keptReason?: string;
  readonly isPopup?: boolean;
  readonly openerTabId?: string;
  readonly adopted?: boolean;
}

export type OmitReason = "sensitive" | "cross_origin" | "closed_shadow" | "unresolved" | "cap" | "strict";

export interface Rect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface ObservedFrame {
  readonly frameId: string;
  readonly parentFrameId: string | null;
  readonly url?: string;
  readonly omitted?: Extract<OmitReason, "cross_origin" | "unresolved">;
}

export const FIELD_KINDS = [
  "text",
  "password",
  "email",
  "number",
  "tel",
  "url",
  "search",
  "date",
  "textarea",
  "contenteditable",
  "select",
  "checkbox",
  "radio",
  "range",
  "file",
  "other",
] as const;
export type FieldKind = (typeof FIELD_KINDS)[number];
const FIELD_KIND_SET: ReadonlySet<string> = new Set(FIELD_KINDS);

export interface FieldState {
  readonly kind: FieldKind;
  readonly filled: boolean;
  readonly required?: boolean;
  readonly checked?: boolean;
  readonly selected?: ReadonlyArray<string>;
}

export const ELEMENT_STATES = [
  "active",
  "checked",
  "mixed",
  "disabled",
  "expanded",
  "pressed",
  "selected",
  "focused",
  "pointer",
  "occluded",
  "offscreen",
] as const;
export type ElementState = (typeof ELEMENT_STATES)[number];
const ELEMENT_STATE_SET: ReadonlySet<string> = new Set(ELEMENT_STATES);

export interface ObservedElement {
  readonly frameId: string;
  readonly backendNodeId: number;
  readonly parentBackendNodeId: number | null;
  readonly role: string;
  readonly name?: string;
  readonly text?: string;
  readonly href?: string;
  readonly field?: FieldState;
  readonly states?: ReadonlyArray<ElementState>;
  readonly level?: number;
  readonly bounds?: Rect;
  readonly omitted?: OmitReason;
}

export interface ObservedDialog {
  readonly type: "alert" | "confirm" | "prompt" | "beforeunload";
  readonly message: string;
}

export interface ObservationLimits {
  readonly maxElements: number;
  readonly maxTextChars: number;
  readonly maxFrames: number;
  readonly maxSelected: number;
  readonly maxNameChars: number;
  readonly maxRunChars: number;
  readonly maxUrlChars: number;
}

export const DEFAULT_OBSERVATION_LIMITS: ObservationLimits = {
  maxElements: 4096,
  maxFrames: 256,
  maxSelected: 64,
  maxTextChars: 100_000,
  maxNameChars: 1024,
  maxRunChars: 4096,
  maxUrlChars: 8192,
};

export interface ObservationDraftElement extends ObservedElement {
  readonly sensitive?: boolean;
}

export interface ObservationDraft {
  readonly ref: AgentTabRef;
  readonly surfaceGeneration: number;
  readonly url: string;
  readonly title: string;
  readonly contentType?: "application/pdf";
  readonly dialog?: ObservedDialog;
  readonly frames: ReadonlyArray<ObservedFrame>;
  readonly elements: ReadonlyArray<ObservationDraftElement>;
  readonly omittedCap?: number;
}

export interface Observation {
  readonly version: typeof OBSERVATION_VERSION;
  readonly ref: AgentTabRef;
  readonly surfaceGeneration: number;
  readonly url: string;
  readonly title: string;
  readonly contentType?: "application/pdf";
  readonly dialog?: ObservedDialog;
  readonly frames: ReadonlyArray<ObservedFrame>;
  readonly elements: ReadonlyArray<ObservedElement>;
  readonly truncated: boolean;
  readonly omitted: {
    readonly total: number;
    readonly byReason: Readonly<Partial<Record<OmitReason, number>>>;
  };
  readonly limits: ObservationLimits;
}

export const LOG_KINDS = [
  "console.log",
  "console.info",
  "console.warn",
  "console.error",
  "console.debug",
  "exception",
  "network_failed",
] as const;
export type LogKind = (typeof LOG_KINDS)[number];
const LOG_KIND_SET: ReadonlySet<string> = new Set(LOG_KINDS);

export interface LogEntry {
  readonly seq: number;
  readonly timestamp: number;
  readonly kind: LogKind;
  readonly text: string;
  readonly network?: { readonly method: string; readonly status?: number; readonly url: string };
}

export interface TabLogs {
  readonly version: typeof LOGS_VERSION;
  readonly ref: AgentTabRef;
  readonly entries: ReadonlyArray<LogEntry>;
  readonly next: number;
  readonly truncated: boolean;
  readonly dropped: number;
  readonly omitted: number;
}

export interface LogsLimits {
  readonly maxEntries: number;
  readonly maxTextChars: number;
  readonly maxEntryChars: number;
  readonly maxUrlChars: number;
}

export const DEFAULT_LOGS_LIMITS: LogsLimits = {
  maxEntries: 100,
  maxTextChars: 24_000,
  maxEntryChars: 2048,
  maxUrlChars: 2048,
};

export const LOG_BUFFER_LIMIT = 600;

export interface ReadPageResult {
  readonly url: string;
  readonly title: string;
  readonly text: string;
  readonly contentType?: string;
  readonly truncated: boolean;
  readonly omitted: Observation["omitted"];
}

const SENSITIVE_OOPIF_HOST_SUFFIXES: ReadonlyArray<string> = [
  "accounts.google.com", "login.microsoftonline.com", "login.live.com", "appleid.apple.com", "idmsa.apple.com",
  "auth0.com", "okta.com", "oktapreview.com", "onelogin.com", "duosecurity.com", "pingidentity.com",
  "cognito-idp.amazonaws.com", "firebaseapp.com", "nid.naver.com", "accounts.kakao.com", "kauth.kakao.com",
  "stripe.com", "stripe.network", "js.stripe.com", "hooks.stripe.com", "paypal.com", "braintreegateway.com",
  "adyen.com", "checkout.com", "squareup.com", "squareupsandbox.com", "shopifypay.com", "klarna.com",
  "tosspayments.com", "inicis.com", "kcp.co.kr", "nicepay.co.kr", "danalpay.com", "kgmobilians.com",
  "kakaopay.com", "pay.naver.com", "payco.com", "iamport.kr", "portone.io",
  "1password.com", "bitwarden.com", "lastpass.com", "dashlane.com", "keepersecurity.com",
  "nordpass.com", "roboform.com", "enpass.io",
  "recaptcha.net", "hcaptcha.com", "challenges.cloudflare.com", "arkoselabs.com", "funcaptcha.com",
  "niceid.co.kr", "kmcert.com", "sci.co.kr", "passauth.co.kr",
];
const SENSITIVE_OOPIF_HOST_LABEL_RE =
  /^(?:auth|oauth|login|signin|sso|idp|identity|passkey|pay|payment|payments|checkout|billing|pg|card|vault|cert)\./i;

/** Fail-closed origin check mirroring desktop Observation.isSensitiveOopifOrigin (BD-201). */
export function isSensitiveOopifOrigin(urlOrOrigin: string): boolean {
  let parsed: URL;
  try {
    parsed = new URL(urlOrOrigin);
  } catch {
    return true;
  }
  if ((parsed.protocol !== "http:" && parsed.protocol !== "https:") || parsed.origin === "null") return true;
  if (parsed.username !== "" || parsed.password !== "") return true;
  const host = parsed.hostname.toLowerCase();
  if (!host) return true;
  if (SENSITIVE_OOPIF_HOST_LABEL_RE.test(host)) return true;
  for (const suffix of SENSITIVE_OOPIF_HOST_SUFFIXES) {
    if (host === suffix || host.endsWith(`.${suffix}`)) return true;
  }
  return false;
}

export const ARIA_ROLES: ReadonlySet<string> = new Set([
  "alert", "alertdialog", "application", "article", "banner", "blockquote", "button", "caption", "cell", "checkbox",
  "code", "columnheader", "combobox", "complementary", "contentinfo", "definition", "deletion", "dialog", "directory",
  "document", "emphasis", "feed", "figure", "form", "generic", "grid", "gridcell", "group", "heading", "img", "image",
  "insertion", "link", "list", "listbox", "listitem", "log", "main", "marquee", "math", "menu", "menubar", "menuitem",
  "menuitemcheckbox", "menuitemradio", "meter", "navigation", "none", "note", "option", "paragraph", "presentation",
  "progressbar", "radio", "radiogroup", "region", "row", "rowgroup", "rowheader", "scrollbar", "search", "searchbox",
  "separator", "slider", "spinbutton", "status", "strong", "subscript", "superscript", "switch", "tab", "table",
  "tablist", "tabpanel", "term", "textbox", "time", "timer", "toolbar", "tooltip", "tree", "treegrid", "treeitem",
  "StaticText", "LineBreak", "text", "iframe", "Iframe", "RootWebArea", "WebArea", "LabelText", "ListMarker",
]);

const HTTP_METHODS: ReadonlySet<string> = new Set([
  "GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "CONNECT", "TRACE",
]);

const SENSITIVE_QUERY_KEYS: ReadonlySet<string> = new Set([
  "token",
  "access_token",
  "refresh_token",
  "id_token",
  "api_key",
  "apikey",
  "key",
  "secret",
  "password",
  "passwd",
  "pwd",
  "auth",
  "authorization",
  "sig",
  "signature",
  "x-amz-signature",
  "x-amz-security-token",
  "x-amz-credential",
  "code",
  "session",
  "session_id",
  "jwt",
  "credential",
  "client_secret",
]);

const DATA_URL_RE = /data:([\w.+-]+\/[\w.+-]+)?[^\s"'<>)]*/gi;
const URL_IN_TEXT_RE = /\b[a-z][a-z0-9+.-]*:\/\/[^\s()<>"'`]+/gi;
const LINE_COL_RE = /(:\d+){1,2}$/;

const SECRET_PATTERNS: ReadonlyArray<RegExp> = [
  /\bBearer\s+[A-Za-z0-9._~+/=-]{8,}/gi,
  /\bBasic\s+[A-Za-z0-9+/=]{12,}/gi,
  /\bsk-(?:proj-|ant-|live-|test-)?[A-Za-z0-9_-]{16,}/g,
  /\bsk_(?:live|test)_[A-Za-z0-9]{16,}/g,
  /\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}/g,
  /\bgithub_pat_[A-Za-z0-9_]{20,}/g,
  /\b(?:AKIA|ASIA)[0-9A-Z]{16}\b/g,
  /\bxox[baprs]-[A-Za-z0-9-]{10,}/g,
  /\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b/g,
];

const NON_SENSITIVE_INPUT_TYPES: ReadonlySet<string> = new Set([
  "checkbox",
  "radio",
  "button",
  "submit",
  "reset",
  "image",
  "range",
  "color",
  "file",
]);

const SENSITIVE_AUTOCOMPLETE_RE =
  /\b(?:current-password|new-password|one-time-code|cc-number|cc-csc|cc-exp|cc-exp-month|cc-exp-year|cc-name)\b/i;
const SENSITIVE_FIELD_HINT_RE =
  /(?:passw(?:or)?d|passwd|secret|otp|totp|2fa|mfa|verification[-_ ]?code|pin[-_ ]?code|cvv|cvc|card[-_ ]?num|credit[-_ ]?card|ssn|social[-_ ]?security|api[-_ ]?key|access[-_ ]?token|private[-_ ]?key|비밀\s*번호|패스워드|암호|인증\s*번호|보안\s*문자|보안\s*코드|주민\s*(?:등록\s*)?번호|카드\s*번호|유효\s*기간|간편\s*비밀\s*번호|결제\s*비밀\s*번호|계좌\s*번호|생년\s*월일)/i;

const CARD_CANDIDATE_RE =
  /(?:^|[^0-9-])([0-9]{4}(?:[ -][0-9]{4}){3}|[0-9]{4}[ -][0-9]{6}[ -][0-9]{4,5}|[0-9]{13,19})(?![0-9]|-[0-9])/g;
const CARD_ISSUER_RE = /^(?:4|5[1-5]|2[2-7]|3[47]|3[0689]|6[0-9]|9)/;

function passesLuhn(digits: string): boolean {
  if (digits.length < 13 || digits.length > 19) return false;
  let sum = 0;
  for (let i = 0; i < digits.length; i += 1) {
    let d = digits.charCodeAt(digits.length - 1 - i) - 48;
    if (d < 0 || d > 9) return false;
    if (i % 2 === 1) {
      d *= 2;
      if (d > 9) d -= 9;
    }
    sum += d;
  }
  return sum % 10 === 0;
}

/** Returns true when `raw` contains a Luhn-valid payment card number (13-19 digits). */
export function containsLuhnCardNumber(raw: string): boolean {
  if (!raw || raw.length < 13) return false;
  CARD_CANDIDATE_RE.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = CARD_CANDIDATE_RE.exec(raw)) !== null) {
    const digits = (match[1] ?? "").replace(/[^0-9]/g, "");
    if (CARD_ISSUER_RE.test(digits) && passesLuhn(digits)) return true;
  }
  return false;
}

export interface SensitiveFieldDescriptor {
  readonly type?: string;
  readonly autocomplete?: string;
  readonly name?: string;
  readonly id?: string;
  readonly ariaLabel?: string;
  readonly placeholder?: string;
  readonly title?: string;
  readonly labelTexts?: ReadonlyArray<string>;
  readonly value?: string;
  readonly maskedByCss?: boolean;
}

/** Classifies whether a form field should be redacted as `omitted: "sensitive"`. */
export function isSensitiveField(desc: SensitiveFieldDescriptor): boolean {
  const type = desc.type?.toLowerCase() ?? "";
  if (NON_SENSITIVE_INPUT_TYPES.has(type)) return false;
  if (type === "password" || desc.maskedByCss === true) return true;
  if (
    isSharedSensitiveField({
      type: desc.type ?? null,
      autocomplete: desc.autocomplete ?? null,
      name: desc.name ?? null,
      id: desc.id ?? null,
    })
  ) {
    return true;
  }
  if (desc.autocomplete && SENSITIVE_AUTOCOMPLETE_RE.test(desc.autocomplete)) return true;
  const hints: Array<string | undefined> = [
    desc.name,
    desc.id,
    desc.ariaLabel,
    desc.placeholder,
    desc.title,
    ...(desc.labelTexts ?? []),
  ];
  for (const hint of hints) {
    if (hint && SENSITIVE_FIELD_HINT_RE.test(hint)) return true;
  }
  if (desc.value && containsLuhnCardNumber(desc.value)) return true;
  return false;
}

function stripDataUrls(text: string): string {
  return text.replace(DATA_URL_RE, (_match, mime: string | undefined) => `data:${mime ?? ""},…`);
}

/** Redacts userinfo and sensitive query parameters from a URL string. */
export function redactUrl(raw: string, dynamicRedactor?: DynamicSecretRedactor): string {
  if (!raw) return raw;
  if (/^data:/i.test(raw)) return stripDataUrls(raw);
  try {
    const parsed = new URL(raw);
    let mutated = false;
    if (parsed.username !== "" || parsed.password !== "") {
      parsed.username = "";
      parsed.password = "";
      mutated = true;
    }
    const keys = [...parsed.searchParams.keys()];
    for (const key of keys) {
      if (SENSITIVE_QUERY_KEYS.has(key.toLowerCase())) {
        parsed.searchParams.set(key, REDACTION_REPLACEMENT);
        mutated = true;
      }
    }
    if (parsed.hash.length > 1 && SENSITIVE_FIELD_HINT_RE.test(parsed.hash)) {
      parsed.hash = "";
      mutated = true;
    }
    const candidate = mutated ? parsed.toString() : raw;
    return redactTokens(candidate, dynamicRedactor);
  } catch {
    return redactTokens(raw, dynamicRedactor);
  }
}

function redactTokens(text: string, dynamicRedactor?: DynamicSecretRedactor): string {
  let result = stripDataUrls(text);
  result = redactSharedText(result);
  for (const pattern of SECRET_PATTERNS) {
    result = result.replace(pattern, REDACTION_REPLACEMENT);
  }
  if (dynamicRedactor) {
    result = dynamicRedactor.redactText(result);
  }
  return result;
}

/** Redacts secret tokens and URL credentials/sensitive query values in free text. */
export function redactText(raw: string, dynamicRedactor?: DynamicSecretRedactor): string {
  if (!raw) return raw;
  const withRedactedUrls = raw.replace(URL_IN_TEXT_RE, (found) => {
    const tail = LINE_COL_RE.exec(found)?.[0] ?? "";
    const location = tail && !/[?#]/.test(found.slice(0, -tail.length)) ? tail : "";
    const base = location ? found.slice(0, -location.length) : found;
    return `${redactUrl(base, dynamicRedactor)}${location}`;
  });
  return redactTokens(withRedactedUrls, dynamicRedactor);
}

/** Strips credentials, query values, and fragment from a log URL. */
export function scrubLogUrl(raw: string, maxChars: number = DEFAULT_LOGS_LIMITS.maxUrlChars): string {
  if (raw.length > maxChars) return "";
  try {
    const parsed = new URL(raw);
    parsed.username = "";
    parsed.password = "";
    parsed.hash = "";
    const keys = [...parsed.searchParams.keys()];
    parsed.search = keys.length > 0 ? `?${keys.map((k) => `${encodeURIComponent(k)}=`).join("&")}` : "";
    return redactTokens(parsed.toString());
  } catch {
    return "";
  }
}

/** Scrubs URLs and redacts secrets inside console/exception log strings. */
export function scrubUrlsInText(text: string, maxUrlChars: number = DEFAULT_LOGS_LIMITS.maxUrlChars): string {
  const scrubbed = text.replace(URL_IN_TEXT_RE, (found) => {
    const tail = LINE_COL_RE.exec(found)?.[0] ?? "";
    const location = tail && !/[?#]/.test(found.slice(0, -tail.length)) ? tail : "";
    const base = location ? found.slice(0, -location.length) : found;
    const clean = scrubLogUrl(base, maxUrlChars);
    return `${clean === "" ? "[url]" : clean}${location}`;
  });
  return redactTokens(scrubbed);
}

function redactEvalString(raw: string, dynamicRedactor?: DynamicSecretRedactor): string {
  const scrubbed = redactText(raw, dynamicRedactor);
  if (!dynamicRedactor?.hasProtectedNumbers) return scrubbed;
  return scrubbed.replace(/\d+(?:\.\d+)?(?:e[+-]?\d+)?/gi, (token) =>
    dynamicRedactor.isProtectedNumber(Number(token)) ? REDACTION_REPLACEMENT : token,
  );
}

/** Recursively redacts strings (both values and JSON object keys) inside an evaluate output. */
export function redactUnknownValue(
  value: unknown,
  depth = 0,
  dynamicRedactor?: DynamicSecretRedactor,
): unknown {
  if (depth > 16) return "[max-depth]";
  if (typeof value === "string") return redactEvalString(value, dynamicRedactor);
  if (typeof value === "bigint") {
    if (dynamicRedactor?.isProtectedNumber(value)) return REDACTION_REPLACEMENT;
    return redactEvalString(value.toString(), dynamicRedactor);
  }
  if (typeof value === "number") {
    if (!Number.isFinite(value)) return null;
    if (dynamicRedactor?.isProtectedNumber(value)) return REDACTION_REPLACEMENT;
    return value;
  }
  if (value === null || typeof value !== "object") return value;
  if (Array.isArray(value)) {
    return value.map((item) => redactUnknownValue(item, depth + 1, dynamicRedactor));
  }
  const out: Record<string, unknown> = {};
  for (const [rawKey, v] of Object.entries(value)) {
    const baseKey = redactEvalString(rawKey, dynamicRedactor);
    let targetKey = baseKey;
    if (Object.prototype.hasOwnProperty.call(out, targetKey)) {
      let suffix = 2;
      while (Object.prototype.hasOwnProperty.call(out, `${baseKey}#${suffix}`)) {
        suffix += 1;
      }
      targetKey = `${baseKey}#${suffix}`;
    }
    Object.defineProperty(out, targetKey, {
      value: redactUnknownValue(v, depth + 1, dynamicRedactor),
      enumerable: true,
      writable: true,
      configurable: true,
    });
  }
  return out;
}

/** Lowers default observation limits without ever raising them. */
export function lowerObservationLimits(requested?: {
  readonly elements?: number;
  readonly totalChars?: number;
}): ObservationLimits {
  if (!requested) return DEFAULT_OBSERVATION_LIMITS;
  const maxElements =
    typeof requested.elements === "number" && Number.isSafeInteger(requested.elements) && requested.elements >= 0
      ? Math.min(requested.elements, DEFAULT_OBSERVATION_LIMITS.maxElements)
      : DEFAULT_OBSERVATION_LIMITS.maxElements;
  const maxTextChars =
    typeof requested.totalChars === "number" && Number.isSafeInteger(requested.totalChars) && requested.totalChars >= 0
      ? Math.min(requested.totalChars, DEFAULT_OBSERVATION_LIMITS.maxTextChars)
      : DEFAULT_OBSERVATION_LIMITS.maxTextChars;
  return {
    ...DEFAULT_OBSERVATION_LIMITS,
    maxElements,
    maxTextChars,
  };
}

function normalizeFieldKind(kind: string): FieldKind {
  return FIELD_KIND_SET.has(kind) ? (kind as FieldKind) : "other";
}

function clampText(text: string, maxSlot: number, budget: { remaining: number; cut: boolean }): string {
  let out = text;
  if (out.length > maxSlot) {
    out = out.slice(0, maxSlot) + TRUNCATION_MARKER;
    budget.cut = true;
  }
  if (out.length > budget.remaining) {
    if (budget.remaining === 0) {
      budget.cut = true;
      return "";
    }
    out = out.slice(0, budget.remaining) + TRUNCATION_MARKER;
    budget.cut = true;
    budget.remaining = 0;
  } else {
    budget.remaining -= out.length;
  }
  return out;
}

/** Finalizes an observation draft with redaction, sensitive-field masking, and lowering-only caps. */
export function finalizeObservation(
  draft: ObservationDraft,
  limits: ObservationLimits = DEFAULT_OBSERVATION_LIMITS,
  dynamicRedactor?: DynamicSecretRedactor,
): Observation {
  const byReason: Partial<Record<OmitReason, number>> = {};
  const addOmit = (reason: OmitReason, count = 1): void => {
    if (count <= 0) return;
    byReason[reason] = (byReason[reason] ?? 0) + count;
  };

  let truncated = false;
  if (typeof draft.omittedCap === "number" && draft.omittedCap > 0) {
    truncated = true;
    addOmit("cap", Math.floor(draft.omittedCap));
  }

  const budget = { remaining: limits.maxTextChars, cut: false };
  const title = clampText(redactText(draft.title, dynamicRedactor), limits.maxNameChars, budget);
  const url = clampText(redactUrl(draft.url, dynamicRedactor), limits.maxUrlChars, budget);

  const dialog: ObservedDialog | undefined = draft.dialog
    ? {
        type: draft.dialog.type,
        message: clampText(redactText(draft.dialog.message, dynamicRedactor), limits.maxRunChars, budget),
      }
    : undefined;

  const extraFrames = Math.max(0, draft.frames.length - limits.maxFrames);
  if (extraFrames > 0) {
    truncated = true;
    addOmit("cap", extraFrames);
  }
  const frames: ObservedFrame[] = [];
  const omittedFrames = new Set<string>();
  const knownFrames = new Set<string>();
  for (const frame of draft.frames.slice(0, limits.maxFrames)) {
    knownFrames.add(frame.frameId);
    if (frame.omitted !== undefined) {
      omittedFrames.add(frame.frameId);
      addOmit(frame.omitted);
      frames.push({
        frameId: frame.frameId,
        parentFrameId: frame.parentFrameId,
        omitted: frame.omitted,
      });
    } else {
      frames.push({
        frameId: frame.frameId,
        parentFrameId: frame.parentFrameId,
        ...(frame.url !== undefined ? { url: clampText(redactUrl(frame.url, dynamicRedactor), limits.maxUrlChars, budget) } : {}),
      });
    }
  }

  const elements: ObservedElement[] = [];
  for (let i = 0; i < draft.elements.length; i += 1) {
    if (elements.length >= limits.maxElements) {
      truncated = true;
      addOmit("cap", draft.elements.length - i);
      break;
    }
    const raw = draft.elements[i];
    if (!raw) continue;
    if (!knownFrames.has(raw.frameId) || omittedFrames.has(raw.frameId)) {
      addOmit(omittedFrames.has(raw.frameId) ? "cross_origin" : extraFrames > 0 ? "cap" : "unresolved");
      continue;
    }

    const role = ARIA_ROLES.has(raw.role) ? raw.role : "generic";
    const states = raw.states?.filter((s): s is ElementState => ELEMENT_STATE_SET.has(s));
    const level =
      typeof raw.level === "number" && Number.isInteger(raw.level) && raw.level >= 1 && raw.level <= 6
        ? raw.level
        : undefined;

    if (raw.sensitive === true || raw.omitted === "sensitive") {
      addOmit("sensitive");
      const sensitiveField: FieldState | undefined = raw.field
        ? {
            kind: normalizeFieldKind(raw.field.kind),
            filled: raw.field.filled,
            ...(raw.field.required !== undefined ? { required: raw.field.required } : {}),
          }
        : undefined;
      elements.push({
        frameId: raw.frameId,
        backendNodeId: raw.backendNodeId,
        parentBackendNodeId: raw.parentBackendNodeId,
        role,
        ...(sensitiveField ? { field: sensitiveField } : {}),
        ...(states && states.length > 0 ? { states } : {}),
        ...(level !== undefined ? { level } : {}),
        ...(raw.bounds ? { bounds: raw.bounds } : {}),
        omitted: "sensitive",
      });
      continue;
    }

    if (raw.omitted !== undefined) {
      addOmit(raw.omitted);
      elements.push({
        frameId: raw.frameId,
        backendNodeId: raw.backendNodeId,
        parentBackendNodeId: raw.parentBackendNodeId,
        role,
        ...(states && states.length > 0 ? { states } : {}),
        ...(level !== undefined ? { level } : {}),
        ...(raw.bounds ? { bounds: raw.bounds } : {}),
        omitted: raw.omitted,
      });
      continue;
    }

    const name = raw.name !== undefined ? clampText(redactText(raw.name, dynamicRedactor), limits.maxNameChars, budget) : undefined;
    const text = raw.text !== undefined ? clampText(redactText(raw.text, dynamicRedactor), limits.maxRunChars, budget) : undefined;
    const href = raw.href !== undefined ? clampText(redactUrl(raw.href, dynamicRedactor), limits.maxUrlChars, budget) : undefined;

    let field: FieldState | undefined;
    if (raw.field) {
      let selected: string[] | undefined;
      if (raw.field.selected) {
        if (raw.field.selected.length > limits.maxSelected) truncated = true;
        selected = raw.field.selected
          .slice(0, limits.maxSelected)
          .map((label) => clampText(redactText(label, dynamicRedactor), limits.maxNameChars, budget));
      }
      field = {
        kind: normalizeFieldKind(raw.field.kind),
        filled: raw.field.filled,
        ...(raw.field.required !== undefined ? { required: raw.field.required } : {}),
        ...(raw.field.checked !== undefined ? { checked: raw.field.checked } : {}),
        ...(selected !== undefined ? { selected } : {}),
      };
    }

    elements.push({
      frameId: raw.frameId,
      backendNodeId: raw.backendNodeId,
      parentBackendNodeId: raw.parentBackendNodeId,
      role,
      ...(name !== undefined && name.length > 0 ? { name } : {}),
      ...(text !== undefined && text.length > 0 ? { text } : {}),
      ...(href !== undefined && href.length > 0 ? { href } : {}),
      ...(field ? { field } : {}),
      ...(states && states.length > 0 ? { states } : {}),
      ...(level !== undefined ? { level } : {}),
      ...(raw.bounds ? { bounds: raw.bounds } : {}),
    });
  }

  if (budget.cut) truncated = true;
  let total = 0;
  for (const value of Object.values(byReason)) {
    if (typeof value === "number") total += value;
  }

  return {
    version: OBSERVATION_VERSION,
    ref: draft.ref,
    surfaceGeneration: draft.surfaceGeneration,
    url,
    title,
    ...(draft.contentType === "application/pdf" ? { contentType: "application/pdf" as const } : {}),
    ...(dialog ? { dialog } : {}),
    frames,
    elements,
    truncated,
    omitted: { total, byReason },
    limits,
  };
}

/** Finalizes bounded, redacted tab logs after a `since` cursor. */
export function finalizeLogs(
  input: {
    readonly ref: AgentTabRef;
    readonly entries: ReadonlyArray<LogEntry>;
    readonly dropped: number;
    readonly since: number;
  },
  limits: LogsLimits = DEFAULT_LOGS_LIMITS,
): TabLogs {
  const buffer = input.entries.length > LOG_BUFFER_LIMIT ? input.entries.slice(-LOG_BUFFER_LIMIT) : input.entries;
  const fresh = buffer.filter((entry) => entry.seq > input.since).sort((a, b) => a.seq - b.seq);
  const picked = fresh.slice(0, limits.maxEntries);
  let omitted = fresh.length - picked.length;
  const budget = { remaining: limits.maxTextChars, cut: false };
  const kept: LogEntry[] = [];

  for (const entry of picked) {
    if (budget.remaining === 0) {
      omitted += 1;
      budget.cut = true;
      continue;
    }
    const kind: LogKind = LOG_KIND_SET.has(entry.kind) ? entry.kind : "console.log";
    const text = clampText(scrubUrlsInText(entry.text, limits.maxUrlChars), limits.maxEntryChars, budget);
    let network: LogEntry["network"];
    if (entry.network) {
      const upper = entry.network.method.toUpperCase();
      const method = HTTP_METHODS.has(upper) ? upper : "OTHER";
      const netUrl = clampText(scrubLogUrl(entry.network.url, limits.maxUrlChars), limits.maxUrlChars, budget);
      network = {
        method,
        url: netUrl,
        ...(typeof entry.network.status === "number" && Number.isInteger(entry.network.status)
          ? { status: entry.network.status }
          : {}),
      };
    }
    kept.push({
      seq: entry.seq,
      timestamp: entry.timestamp,
      kind,
      text,
      ...(network ? { network } : {}),
    });
  }

  const last = kept.length > 0 ? kept[kept.length - 1] : undefined;
  return {
    version: LOGS_VERSION,
    ref: input.ref,
    entries: kept,
    next: last ? last.seq : input.since,
    truncated: budget.cut || omitted > 0,
    dropped: input.dropped + (input.entries.length - buffer.length),
    omitted,
  };
}

/** Extracts readable page text from a finalized observation. */
export function buildReadPage(obs: Observation, maxChars?: number): ReadPageResult {
  const chunks: string[] = [];
  for (const el of obs.elements) {
    if (el.omitted !== undefined) continue;
    const piece = el.text?.trim() || (el.role !== "text" ? el.name?.trim() : "");
    if (piece) chunks.push(piece);
  }
  let text = chunks.join("\n");
  let cut = false;
  if (maxChars !== undefined && text.length > maxChars) {
    text = text.slice(0, maxChars);
    cut = true;
  }
  return {
    url: obs.url,
    title: obs.title,
    text,
    truncated: obs.truncated || cut,
    omitted: obs.omitted,
  };
}

export {
  evaluateCondition,
  findByRoleSelector,
  globMatches,
  parseCondition,
  parseRoleSelector,
  parseTarget,
} from "./conditions.ts";
