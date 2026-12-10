// In-page wait and action witness scripts shared by the Desktop browser and the headless helper.
// Both run in an isolated world and hand back booleans, counters and non-reversible hashes only:
// they never return page text, and never read the value of a password or other sensitive field.

/** A DOM wait checked inside the page (MutationObserver + animation frame, immediate first check). */
export interface PageWaitArgs {
  readonly selector?: string;
  readonly text?: string;
  readonly state?: string;
  readonly enabled?: boolean;
  readonly checked?: boolean;
  readonly selected?: boolean;
  readonly timeoutMs: number;
}

export type PageWaitReason =
  | "invalid_selector"
  | "selector_not_found"
  | "not_visible"
  | "still_visible"
  | "still_attached"
  | "state_mismatch"
  | "text_not_found";

export interface PageWaitResult {
  readonly met: boolean;
  readonly elapsedMs: number;
  readonly selectorMatched?: boolean;
  readonly reason?: PageWaitReason;
}

/** What one witness read returns: the document's id, mutation and event counters, and the focused field's hashes. */
export interface PageActionWitness {
  readonly docId: string;
  readonly mutSeq: number;
  readonly eventSeq: number;
  readonly quietMs: number;
  readonly activeElement?: PageActiveElement | null;
}

export interface PageActiveElement {
  readonly tagName?: string;
  readonly focusId?: number;
  readonly filled?: boolean;
  readonly checked?: boolean;
  readonly expanded?: boolean;
  readonly valueHash?: string;
  readonly textHash?: string;
  readonly selectionStart?: number;
  readonly selectionEnd?: number;
}

export interface PageWitnessArgs {
  /** Wait (up to settleMs) for a mutation or input event past these counters before reading. */
  readonly sinceMutSeq?: number;
  readonly sinceEventSeq?: number;
  readonly settleMs?: number;
  readonly readActiveElement?: boolean;
}

/** Mutation evidence needs this long without a structural mutation before the action (a busy page proves nothing). */
export const WITNESS_QUIET_MS = 200;
/** Upper bound for the in-page wait; the caller's deadline usually ends it first. */
export const MAX_PAGE_WAIT_MS = 120_000;

const PAGE_WAIT_FUNCTION = `function (args) {
  var started = Date.now();
  function norm(s) { return String(s).replace(/\\s+/g, " ").trim(); }
  var needle = typeof args.text === "string" ? norm(args.text) : null;
  function visible(el) {
    if (!el.isConnected) return false;
    if (typeof el.checkVisibility === "function") {
      if (!el.checkVisibility({ visibilityProperty: true })) return false;
    } else {
      var st = getComputedStyle(el);
      if (st.display === "none" || st.visibility === "hidden" || st.visibility === "collapse") return false;
    }
    var r = el.getBoundingClientRect();
    return r.width > 0 || r.height > 0;
  }
  function attr(el, name) { return typeof el.getAttribute === "function" ? el.getAttribute(name) : null; }
  function isEnabled(el) { return !(el.disabled === true || attr(el, "aria-disabled") === "true"); }
  function isChecked(el) { return el.checked === true || attr(el, "aria-checked") === "true"; }
  function isSelected(el) { return el.selected === true || attr(el, "aria-selected") === "true"; }
  function hasState(el, name) {
    if (name === "enabled") return isEnabled(el);
    if (name === "disabled") return !isEnabled(el);
    if (name === "checked") return isChecked(el);
    if (name === "selected") return isSelected(el);
    if (name === "focused") return el.ownerDocument && el.ownerDocument.activeElement === el;
    if (name === "expanded") return attr(el, "aria-expanded") === "true" || el.open === true;
    if (name === "collapsed") return attr(el, "aria-expanded") === "false";
    if (name === "pressed") return attr(el, "aria-pressed") === "true";
    if (name === "editable") return el.isContentEditable === true || ((el.tagName === "INPUT" || el.tagName === "TEXTAREA") && !el.readOnly && !el.disabled);
    return false;
  }
  function textPresent() {
    var root = document.body || document.documentElement;
    if (!root) return false;
    if (norm(root.innerText || "").indexOf(needle) !== -1) return true;
    var named = document.querySelectorAll("[aria-label],input[type=submit],input[type=button],input[type=reset],img[alt]");
    for (var i = 0; i < named.length && i < 5000; i += 1) {
      var el = named[i];
      var label = el.tagName === "INPUT" ? el.value : el.tagName === "IMG" ? attr(el, "alt") : attr(el, "aria-label");
      if (label && norm(label).indexOf(needle) !== -1 && visible(el)) return true;
    }
    return false;
  }
  function check() {
    var matched;
    if (typeof args.selector === "string") {
      var el = null;
      try { el = document.querySelector(args.selector); } catch (e) { return { met: false, final: true, selectorMatched: false, reason: "invalid_selector" }; }
      var want = args.state;
      matched = el !== null;
      if (!el) {
        if (want !== "hidden" && want !== "detached") return { met: false, selectorMatched: false, reason: "selector_not_found" };
      } else {
        if (want === "detached") return { met: false, selectorMatched: true, reason: "still_attached" };
        if (want === "visible" && !visible(el)) return { met: false, selectorMatched: true, reason: "not_visible" };
        if (want === "hidden" && visible(el)) return { met: false, selectorMatched: true, reason: "still_visible" };
        if (typeof want === "string" && want !== "visible" && want !== "hidden" && want !== "attached" && !hasState(el, want)) {
          return { met: false, selectorMatched: true, reason: "state_mismatch" };
        }
        if (typeof args.enabled === "boolean" && isEnabled(el) !== args.enabled) return { met: false, selectorMatched: true, reason: "state_mismatch" };
        if (typeof args.checked === "boolean" && isChecked(el) !== args.checked) return { met: false, selectorMatched: true, reason: "state_mismatch" };
        if (typeof args.selected === "boolean" && isSelected(el) !== args.selected) return { met: false, selectorMatched: true, reason: "state_mismatch" };
      }
    }
    if (needle !== null && !textPresent()) return { met: false, selectorMatched: matched, reason: "text_not_found" };
    return { met: true, selectorMatched: matched };
  }
  function fin(r) {
    var out = { met: r.met === true, elapsedMs: Date.now() - started };
    if (typeof r.selectorMatched === "boolean") out.selectorMatched = r.selectorMatched;
    if (!out.met && r.reason) out.reason = r.reason;
    return out;
  }
  var first = check();
  if (first.met || first.final || !(args.timeoutMs > 0)) return Promise.resolve(fin(first));
  return new Promise(function (resolve) {
    var done = false;
    var token = 0;
    var ran = 0;
    var mo = null;
    var poll = null;
    var timer = null;
    function finish(r) {
      if (done) return;
      done = true;
      if (mo) mo.disconnect();
      clearInterval(poll);
      clearTimeout(timer);
      resolve(fin(r));
    }
    function run(t) {
      if (done || t <= ran) return;
      ran = t;
      var r = check();
      if (r.met || r.final) finish(r);
    }
    function schedule() {
      if (done || token > ran) return;
      token += 1;
      var t = token;
      if (typeof requestAnimationFrame === "function" && document.visibilityState === "visible") requestAnimationFrame(function () { run(t); });
      setTimeout(function () { run(t); }, 16);
    }
    mo = new MutationObserver(schedule);
    mo.observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
    poll = setInterval(schedule, 100);
    timer = setTimeout(function () { finish(check()); }, Math.min(args.timeoutMs, ${MAX_PAGE_WAIT_MS}));
  });
}`;

const PAGE_WITNESS_FUNCTION = `function (args) {
  var key = "__goat2ActionWitness";
  var now = function () { return typeof performance !== "undefined" ? performance.now() : Date.now(); };
  var w = globalThis[key];
  if (!w) {
    w = { docId: Math.random().toString(36).slice(2) + now().toString(36).replace(".", ""), mut: 0, ev: 0, lastAt: now(), ids: new WeakMap(), nextId: 1, wake: [] };
    var meaningful = /^(?:aria-|open$|hidden$|class$|style$|disabled$|checked$|selected$|value$|src$|href$|role$)/;
    var notify = function () { var list = w.wake; w.wake = []; for (var i = 0; i < list.length; i += 1) list[i](); };
    new MutationObserver(function (records) {
      var structural = 0;
      for (var i = 0; i < records.length; i += 1) {
        var r = records[i];
        if (r.type === "attributes") { if (meaningful.test(r.attributeName || "")) structural += 1; continue; }
        if (r.type !== "childList") continue;
        var nodes = [r.addedNodes, r.removedNodes];
        for (var n = 0; n < 2; n += 1) for (var j = 0; j < nodes[n].length; j += 1) if (nodes[n][j].nodeType === 1) structural += 1;
      }
      if (structural === 0) return;
      w.mut += structural;
      w.lastAt = now();
      notify();
    }).observe(document, { subtree: true, childList: true, attributes: true });
    var onEvent = function () { w.ev += 1; notify(); };
    ["input", "change", "toggle"].forEach(function (type) { document.addEventListener(type, onEvent, true); });
    document.addEventListener("focusin", notify, true);
    globalThis[key] = w;
  }
  function hashText(str) {
    var h1 = 0x811c9dc5, h2 = 0x811c9dc5;
    for (var i = 0; i < str.length; i += 1) {
      var c = str.charCodeAt(i);
      h1 = Math.imul(h1 ^ c, 0x01000193) >>> 0;
      h2 = Math.imul(h2 ^ (c + i), 0x85ebca6b) >>> 0;
    }
    return h1.toString(16).padStart(8, "0") + h2.toString(16).padStart(8, "0");
  }
  function active() {
    var el = document.activeElement;
    while (el && el.shadowRoot && el.shadowRoot.activeElement) el = el.shadowRoot.activeElement;
    if (!el || el === document.body || el === document.documentElement) return null;
    var getAttr = function (name) { return typeof el.getAttribute === "function" ? (el.getAttribute(name) || "") : ""; };
    var tag = (el.tagName || "").toUpperCase();
    var type = tag === "INPUT" ? String(el.type || getAttr("type") || "text").toLowerCase() : "";
    var plain = { checkbox: 1, radio: 1, button: 1, submit: 1, reset: 1, image: 1, range: 1, color: 1, file: 1 };
    var ac = getAttr("autocomplete").toLowerCase();
    var style = getComputedStyle(el);
    var sec = String(style.getPropertyValue("-webkit-text-security") || "").trim().toLowerCase();
    var hints = [el.name || "", el.id || "", getAttr("aria-label"), getAttr("placeholder"), getAttr("title")];
    if (el.labels) for (var li = 0; li < el.labels.length; li += 1) hints.push(el.labels[li].textContent || "");
    var hintRe = /(?:passw(?:or)?d|passwd|passcode|secret|token|otp|totp|2fa|mfa|verification[-_ ]?code|security[-_ ]?code|pin[-_ ]?code|cvv|cvc|csc|card[-_ ]?num|credit[-_ ]?card|ssn|social[-_ ]?security|api[-_ ]?key|private[-_ ]?key|비밀\\s*번호|패스워드|암호|인증\\s*번호|보안\\s*문자|보안\\s*코드|주민\\s*(?:등록\\s*)?번호|카드\\s*번호|유효\\s*기간|계좌\\s*번호|생년\\s*월일)/i;
    var sensitive = !(tag === "INPUT" && plain[type]) &&
      (type === "password" || (sec !== "" && sec !== "none") || ac.indexOf("password") !== -1 || ac.indexOf("cc-") !== -1 || ac === "one-time-code" || hintRe.test(hints.join(" ")));
    if (!w.ids.has(el)) { w.ids.set(el, w.nextId); w.nextId += 1; }
    var out = { tagName: tag, focusId: w.ids.get(el) };
    var expanded = getAttr("aria-expanded");
    if (expanded === "true" || expanded === "false") out.expanded = expanded === "true";
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") {
      var val = typeof el.value === "string" ? el.value : "";
      out.filled = val.length > 0;
      if (type === "checkbox" || type === "radio") out.checked = el.checked === true;
      if (!sensitive) {
        out.valueHash = hashText(val);
        try { if (typeof el.selectionStart === "number") { out.selectionStart = el.selectionStart; out.selectionEnd = el.selectionEnd; } } catch (e) {}
      }
    } else if (el.isContentEditable) {
      var txt = el.textContent || "";
      out.filled = txt.length > 0;
      if (!sensitive) out.valueHash = hashText(txt);
    } else if (!sensitive) {
      out.textHash = hashText((el.textContent || "").trim().slice(0, 4096));
    }
    return out;
  }
  function read() {
    var out = { docId: w.docId, mutSeq: w.mut, eventSeq: w.ev, quietMs: Math.max(0, Math.round(now() - w.lastAt)) };
    if (args.readActiveElement) out.activeElement = active();
    return out;
  }
  var settle = typeof args.settleMs === "number" ? Math.max(0, Math.min(args.settleMs, 1000)) : 0;
  var moved = function () {
    return (typeof args.sinceMutSeq === "number" && w.mut > args.sinceMutSeq) || (typeof args.sinceEventSeq === "number" && w.ev > args.sinceEventSeq);
  };
  if (settle === 0 || moved()) return Promise.resolve(read());
  return new Promise(function (resolve) {
    var done = false;
    var finish = function () { if (done) return; done = true; resolve(read()); };
    var timer = setTimeout(finish, settle);
    // One task after the first change lets the rest of that update land before the read.
    w.wake.push(function () { clearTimeout(timer); setTimeout(finish, 0); });
  });
}`;

/** The expression that runs the in-page wait; awaitPromise + returnByValue. */
export function pageWaitExpression(args: PageWaitArgs): string {
  return `(${PAGE_WAIT_FUNCTION})(${JSON.stringify(args)})`;
}

/** The expression that reads (and on first use installs) the action witness; awaitPromise + returnByValue. */
export function pageWitnessExpression(args: PageWitnessArgs): string {
  return `(${PAGE_WITNESS_FUNCTION})(${JSON.stringify(args)})`;
}

const WAIT_REASONS: ReadonlySet<string> = new Set([
  "invalid_selector",
  "selector_not_found",
  "not_visible",
  "still_visible",
  "still_attached",
  "state_mismatch",
  "text_not_found",
]);

export function parsePageWaitResult(raw: unknown): PageWaitResult | null {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  if (typeof obj["met"] !== "boolean" || typeof obj["elapsedMs"] !== "number" || !Number.isFinite(obj["elapsedMs"])) return null;
  const reason = obj["reason"];
  return {
    met: obj["met"],
    elapsedMs: Math.max(0, Math.round(obj["elapsedMs"])),
    ...(typeof obj["selectorMatched"] === "boolean" ? { selectorMatched: obj["selectorMatched"] } : {}),
    ...(typeof reason === "string" && WAIT_REASONS.has(reason) ? { reason: reason as PageWaitReason } : {}),
  };
}

const isCount = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0;

function parseActive(raw: unknown): PageActiveElement | null | undefined {
  if (raw === null) return null;
  if (raw === undefined || typeof raw !== "object" || Array.isArray(raw)) return undefined;
  const obj = raw as Record<string, unknown>;
  const hash = (value: unknown): value is string => typeof value === "string" && /^[0-9a-f]{16}$/.test(value);
  return {
    ...(typeof obj["tagName"] === "string" && obj["tagName"].length <= 64 ? { tagName: obj["tagName"] } : {}),
    ...(isCount(obj["focusId"]) ? { focusId: obj["focusId"] } : {}),
    ...(typeof obj["filled"] === "boolean" ? { filled: obj["filled"] } : {}),
    ...(typeof obj["checked"] === "boolean" ? { checked: obj["checked"] } : {}),
    ...(typeof obj["expanded"] === "boolean" ? { expanded: obj["expanded"] } : {}),
    ...(hash(obj["valueHash"]) ? { valueHash: obj["valueHash"] } : {}),
    ...(hash(obj["textHash"]) ? { textHash: obj["textHash"] } : {}),
    ...(isCount(obj["selectionStart"]) ? { selectionStart: obj["selectionStart"] } : {}),
    ...(isCount(obj["selectionEnd"]) ? { selectionEnd: obj["selectionEnd"] } : {}),
  };
}

export function parsePageActionWitness(raw: unknown): PageActionWitness | null {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  const docId = obj["docId"];
  if (typeof docId !== "string" || docId.length === 0 || docId.length > 64) return null;
  if (!isCount(obj["mutSeq"]) || !isCount(obj["eventSeq"]) || !isCount(obj["quietMs"])) return null;
  const activeElement = parseActive(obj["activeElement"]);
  return {
    docId,
    mutSeq: obj["mutSeq"],
    eventSeq: obj["eventSeq"],
    quietMs: obj["quietMs"],
    ...(activeElement !== undefined ? { activeElement } : {}),
  };
}

/**
 * Evidence two witness reads prove for an action: a replaced document, input/change/toggle events, or structural DOM
 * mutations on a page that was quiet before the action. type_text never confirms on mutations alone.
 */
export function witnessMutationEvidence(op: string, before: PageActionWitness | null | undefined, after: PageActionWitness | null | undefined): ReadonlyArray<string> {
  if (!before || !after) return [];
  if (before.docId !== after.docId) return op === "type_text" ? [] : ["observed:navigation"];
  const evidence: string[] = [];
  if (op !== "hover" && after.eventSeq > before.eventSeq) evidence.push("observed:input_event");
  if (op !== "type_text" && after.mutSeq > before.mutSeq && before.quietMs >= WITNESS_QUIET_MS) evidence.push("observed:dom_mutated");
  return evidence;
}

/** Evidence from the focused element before and after (hashes, focus identity, checked and expanded state). */
export function witnessActiveEvidence(op: string, before: PageActionWitness | null | undefined, after: PageActionWitness | null | undefined): ReadonlyArray<string> {
  if (!before || !after || before.docId !== after.docId) return [];
  const a = before.activeElement;
  const b = after.activeElement;
  if (a === undefined || b === undefined) return [];
  const evidence: string[] = [];
  const typing = op === "type_text";
  if (a === null || b === null) {
    if (a === null && b !== null && op !== "type_text") evidence.push("observed:focus_changed");
    return evidence;
  }
  const focusMoved = a.focusId !== undefined && b.focusId !== undefined && a.focusId !== b.focusId;
  if (focusMoved && !typing) evidence.push("observed:focus_changed");
  if (!focusMoved) {
    if ((a.checked !== b.checked || a.expanded !== b.expanded) && !typing) evidence.push("observed:state_changed");
    const valueMoved =
      (a.filled !== undefined && b.filled !== undefined && a.filled !== b.filled) ||
      (a.valueHash !== undefined && b.valueHash !== undefined && a.valueHash !== b.valueHash);
    const caretMoved = op === "press_key" && (a.selectionStart !== b.selectionStart || a.selectionEnd !== b.selectionEnd);
    if (valueMoved || caretMoved) evidence.push("observed:value_changed");
    if (!typing && a.textHash !== undefined && b.textHash !== undefined && a.textHash !== b.textHash) evidence.push("observed:dom_changed");
  }
  return evidence;
}
