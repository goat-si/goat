import { REDACTION_REPLACEMENT } from "@goat2/secret-redaction";

export interface DynamicCookieEntry {
  readonly name: string;
  readonly value: string;
  readonly httpOnly?: boolean;
}

export interface DynamicSecretsSnapshot {
  readonly sensitiveValues: ReadonlyArray<string>;
  readonly cookies: ReadonlyArray<DynamicCookieEntry>;
}

export interface DynamicSecretRedactor {
  readonly hasProtectedNumbers: boolean;
  redactText(text: string): string;
  isProtectedNumber(value: number | bigint): boolean;
}

const LOW_ENTROPY_DYNAMIC_TOKENS: ReadonlySet<string> = new Set(["on", "off", "true", "false", "yes", "no"]);
const UI_PREFERENCE_COOKIE_NAME_RE =
  /^(?:theme|mdn[-_]?theme|color[-_]?(?:scheme|mode)|dark[-_]?mode|lang|language|locale|preferred[-_]?locale|i18n[-_]?prefs?|lc-[a-z0-9_-]+|currency|timezone|tz|region|country|skin|layout|view|sort|consent|cookie[-_]?consent|optanon[-_]?consent|gdpr|ccpa|euconsent|sp-cdn|csm-hit|ab[-_]?test|pref|prefs|ui[-_]?prefs?|font[-_]?size|sidebar|banner|dismissed|_ga(?:_[a-z0-9]+)?|_gid|_gat|_fbp|_gcl_[a-z]+)$/i;
const SECRET_COOKIE_NAME_RE =
  /token|secret|passw|session|credential|authoriz|^auth$|api[-_]?key|csrf|xsrf|otp|cvc|cvv|^sid$|(?:^|[._-])sid$/i;
const MAX_DYNAMIC_PATTERN_SOURCE = 24_576;

function escapeNeedleRegex(form: string): string {
  return form
    .replace(/[.*+?^${}()|[\]\\]/g, "\\$&")
    .replace(/%([0-9A-Fa-f])([0-9A-Fa-f])/g, (_, hi: string, lo: string) =>
      `%[${hi.toLowerCase()}${hi.toUpperCase()}][${lo.toLowerCase()}${lo.toUpperCase()}]`,
    );
}

function expandSecretForms(raw: string): string[] {
  const forms = new Set<string>();
  const wellFormed = typeof raw.toWellFormed === "function" ? raw.toWellFormed() : raw;
  const bases = wellFormed === raw ? [raw] : [raw, wellFormed];
  for (const base of bases) {
    forms.add(base);
    forms.add(JSON.stringify(base).slice(1, -1));
    try {
      forms.add(encodeURIComponent(base));
    } catch {
      // Ignore unpaired surrogates; wellFormed variant handles them.
    }
    try {
      forms.add(new URLSearchParams({ v: base }).toString().slice(2));
    } catch {
      // Ignore encoding errors on invalid code units.
    }
  }
  return [...forms];
}

function compileNeedleBatches(items: ReadonlyArray<{ readonly form: string; readonly word: boolean }>): ReadonlyArray<RegExp> {
  if (items.length === 0) return [];
  const sorted = [...items].sort((a, b) => b.form.length - a.form.length);
  const compiled: RegExp[] = [];
  let batch: string[] = [];
  let size = 0;
  const flush = (): void => {
    if (batch.length === 0) return;
    try {
      compiled.push(new RegExp(batch.join("|"), "gu"));
    } catch {
      for (const piece of batch) {
        try {
          compiled.push(new RegExp(piece, "gu"));
        } catch {
          // Skip uncompilable piece.
        }
      }
    }
    batch = [];
    size = 0;
  };
  for (const { form, word } of sorted) {
    const lit = escapeNeedleRegex(form);
    const expr = word ? `(?<![\\p{L}\\p{N}_])${lit}(?![\\p{L}\\p{N}_])` : lit;
    if (size + expr.length + 1 > MAX_DYNAMIC_PATTERN_SOURCE) {
      flush();
    }
    batch.push(expr);
    size += expr.length + 1;
  }
  flush();
  return compiled;
}

/** Merges multiple dynamic secret snapshots (e.g. pre- and post-evaluate). */
export function mergeDynamicSecrets(
  snapshots: ReadonlyArray<DynamicSecretsSnapshot | null | undefined>,
): DynamicSecretsSnapshot {
  const sensitiveValues = new Set<string>();
  const cookies: DynamicCookieEntry[] = [];
  const seenCookies = new Set<string>();
  for (const snap of snapshots) {
    if (!snap) continue;
    for (const v of snap.sensitiveValues) {
      if (typeof v === "string" && v.length > 0) sensitiveValues.add(v);
    }
    for (const c of snap.cookies) {
      if (!c || typeof c.value !== "string" || c.value.length === 0) continue;
      const key = `${c.name}\0${c.value}\0${c.httpOnly === true ? "1" : "0"}`;
      if (!seenCookies.has(key)) {
        seenCookies.add(key);
        cookies.push(c);
      }
    }
  }
  return { sensitiveValues: [...sensitiveValues], cookies };
}

/** Compiles dynamic page-secret & cookie needles for headless evaluate/observe/read_page masking. */
export function createDynamicSecretRedactor(snapshot: DynamicSecretsSnapshot): DynamicSecretRedactor | undefined {
  const needles = new Map<string, boolean>();
  const protectedNums = new Set<number>();
  const protectedBigInts = new Set<string>();

  const addNeedle = (form: string, word: boolean): void => {
    const prev = needles.get(form);
    if (prev === undefined || (prev && !word)) {
      needles.set(form, word);
    }
  };

  for (const raw of snapshot.sensitiveValues) {
    if (typeof raw !== "string") continue;
    const trimmed = raw.trim();
    if (trimmed.length < 3 || LOW_ENTROPY_DYNAMIC_TOKENS.has(trimmed.toLowerCase())) continue;
    const isShortDigits = /^\d{3,6}$/.test(trimmed);
    const shortVal = trimmed.length < 4;
    for (const form of expandSecretForms(raw)) {
      if (form.length < 3) continue;
      addNeedle(form, shortVal || isShortDigits || form.length < 4 || /^\d{3,6}$/.test(form));
    }
    if (/^[\d\s+().-]+$/.test(trimmed)) {
      const digits = trimmed.replace(/\D/g, "");
      if (digits.length >= 3) {
        protectedNums.add(Number(digits));
        protectedBigInts.add(digits);
      }
    }
  }

  for (const cookie of snapshot.cookies) {
    if (!cookie || typeof cookie.value !== "string" || cookie.value.length === 0) continue;
    const val = cookie.value;
    const trimmed = val.trim();
    if (trimmed.length < 3 || LOW_ENTROPY_DYNAMIC_TOKENS.has(trimmed.toLowerCase())) continue;
    const secretNamed = SECRET_COOKIE_NAME_RE.test(cookie.name);
    if (cookie.httpOnly !== true && !secretNamed && UI_PREFERENCE_COOKIE_NAME_RE.test(cookie.name)) {
      continue;
    }
    if (cookie.httpOnly !== true && !secretNamed && trimmed.length < 6) {
      continue;
    }
    const wordOnly = trimmed.length < 6;
    for (const form of expandSecretForms(val)) {
      if (form.length < 3) continue;
      addNeedle(form, wordOnly || form.length < 4);
      if (cookie.name) {
        addNeedle(`${cookie.name}=${form}`, false);
      }
    }
  }

  const patterns = compileNeedleBatches([...needles.entries()].map(([form, word]) => ({ form, word })));
  if (patterns.length === 0 && protectedNums.size === 0) return undefined;

  return {
    hasProtectedNumbers: protectedNums.size > 0,
    redactText(text: string): string {
      if (!text || patterns.length === 0) return text;
      let out = text;
      for (const re of patterns) {
        re.lastIndex = 0;
        out = out.replace(re, REDACTION_REPLACEMENT);
      }
      return out;
    },
    isProtectedNumber(value: number | bigint): boolean {
      if (typeof value === "bigint") {
        const str = value.toString();
        return protectedBigInts.has(str) || protectedNums.has(Number(value));
      }
      return Number.isFinite(value) && protectedNums.has(value);
    },
  };
}

/**
 * Isolated-world script that collects non-empty values currently held in sensitive form controls
 * and contenteditable elements (including open shadow roots) so evaluate/observe/read_page mask them.
 */
export const DOM_COLLECT_SENSITIVE_VALUES_SCRIPT = `(function() {
  var SENSITIVE_AC = /\\b(?:current-password|new-password|one-time-code|cc-number|cc-csc|cc-exp|cc-exp-month|cc-exp-year|cc-name)\\b/i;
  var SENSITIVE_HINT = /(?:passw(?:or)?d|passwd|secret|otp|totp|2fa|mfa|verification[-_ ]?code|pin[-_ ]?code|cvv|cvc|card[-_ ]?num|credit[-_ ]?card|ssn|social[-_ ]?security|api[-_ ]?key|access[-_ ]?token|private[-_ ]?key|비밀\\s*번호|패스워드|암호|인증\\s*번호|보안\\s*문자|보안\\s*코드|주민\\s*(?:등록\\s*)?번호|카드\\s*번호|유효\\s*기간|간편\\s*비밀\\s*번호|결제\\s*비밀\\s*번호|계좌\\s*번호|생년\\s*월일)/i;
  var EXCLUDED_TYPES = { checkbox: true, radio: true, button: true, submit: true, reset: true, image: true, range: true, color: true, file: true };
  var CARD_RE = /(?:^|[^0-9-])([0-9]{4}(?:[ -][0-9]{4}){3}|[0-9]{4}[ -][0-9]{6}[ -][0-9]{4,5}|[0-9]{13,19})(?![0-9]|-[0-9])/g;
  var ISSUER_RE = /^(?:4|5[1-5]|2[2-7]|3[47]|3[0689]|6[0-9]|9)/;
  function passesLuhn(d) {
    if (d.length < 13 || d.length > 19) return false;
    var s = 0;
    for (var i = 0; i < d.length; i += 1) {
      var n = d.charCodeAt(d.length - 1 - i) - 48;
      if (i % 2 === 1) { n *= 2; if (n > 9) n -= 9; }
      s += n;
    }
    return s % 10 === 0;
  }
  function hasLuhn(raw) {
    if (!raw || raw.length < 13) return false;
    CARD_RE.lastIndex = 0;
    var m;
    while ((m = CARD_RE.exec(raw)) !== null) {
      var d = (m[1] || "").replace(/[^0-9]/g, "");
      if (ISSUER_RE.test(d) && passesLuhn(d)) return true;
    }
    return false;
  }
  var out = [];
  var seen = new Set();
  var MAX_VALUES = 256;
  var MAX_CHARS = 16384;
  function collectHints(el, root) {
    var hints = [
      el.getAttribute("name") || "",
      el.getAttribute("id") || "",
      el.getAttribute("aria-label") || "",
      el.getAttribute("placeholder") || "",
      el.getAttribute("title") || ""
    ];
    var lb = el.getAttribute("aria-labelledby");
    if (lb) {
      var ids = lb.trim().split(/\\s+/);
      for (var i = 0; i < ids.length; i += 1) {
        var r = (root.getElementById ? root.getElementById(ids[i]) : null) || document.getElementById(ids[i]);
        if (r && r.textContent) hints.push(r.textContent);
      }
    }
    if (el.labels && el.labels.length > 0) {
      for (var j = 0; j < el.labels.length; j += 1) {
        if (el.labels[j] && el.labels[j].textContent) hints.push(el.labels[j].textContent);
      }
    }
    var id = el.getAttribute("id") || "";
    if (id) {
      try {
        var esc = typeof CSS !== "undefined" && typeof CSS.escape === "function" ? CSS.escape(id) : id.replace(/["\\\\]/g, "\\\\$&");
        var fl = (root.querySelector ? root.querySelector('label[for="' + esc + '"]') : null) || document.querySelector('label[for="' + esc + '"]');
        if (fl && fl.textContent) hints.push(fl.textContent);
      } catch (e) {}
    }
    if (typeof el.closest === "function") {
      var pl = el.closest("label");
      if (pl && pl.textContent) hints.push(pl.textContent);
    }
    return hints;
  }
  function visitRoot(root) {
    if (!root || out.length >= MAX_VALUES) return;
    var els = root.querySelectorAll ? root.querySelectorAll('input, textarea, [contenteditable]:not([contenteditable="false"])') : [];
    for (var i = 0; i < els.length && out.length < MAX_VALUES; i += 1) {
      var el = els[i];
      var tag = el.tagName ? el.tagName.toUpperCase() : "";
      var type = tag === "INPUT" ? (el.getAttribute("type") || "text").toLowerCase() : "";
      if (tag === "INPUT" && EXCLUDED_TYPES[type]) continue;
      var val = (tag === "INPUT" || tag === "TEXTAREA") ? (typeof el.value === "string" ? el.value : "") : (el.textContent || "");
      if (!val || val.length < 3 || val.length > MAX_CHARS) continue;
      var style = typeof getComputedStyle === "function" ? getComputedStyle(el) : null;
      var ts = String(style ? (style.getPropertyValue("-webkit-text-security") || style.webkitTextSecurity || "") : "").trim().toLowerCase();
      var sensitive = type === "password" || (ts !== "" && ts !== "none") || SENSITIVE_AC.test(el.getAttribute("autocomplete") || "");
      if (!sensitive) {
        var hints = collectHints(el, root);
        for (var h = 0; h < hints.length; h += 1) {
          if (hints[h] && SENSITIVE_HINT.test(hints[h])) { sensitive = true; break; }
        }
      }
      if (!sensitive && hasLuhn(val)) sensitive = true;
      if (sensitive && !seen.has(val)) {
        seen.add(val);
        out.push(val);
      }
    }
    var hosts = root.querySelectorAll ? root.querySelectorAll("*") : [];
    for (var k = 0; k < hosts.length && out.length < MAX_VALUES; k += 1) {
      if (hosts[k].shadowRoot) visitRoot(hosts[k].shadowRoot);
    }
  }
  visitRoot(document);
  return out;
})`;
