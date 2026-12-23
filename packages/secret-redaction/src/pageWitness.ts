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
  | "text_not_found"
  | "text_offscreen";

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
  /** The same field's filled flag and value hash when it last got focus (no hash for a sensitive field). */
  readonly focusFilled?: boolean;
  readonly focusValueHash?: string;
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
  var hintRe = /(?:passw(?:or)?d|passwd|passcode|secret|token|otp|totp|2fa|mfa|verification[-_ ]?code|security[-_ ]?code|pin[-_ ]?code|cvv|cvc|csc|card[-_ ]?num|credit[-_ ]?card|ssn|social[-_ ]?security|api[-_ ]?key|private[-_ ]?key|비밀\\s*번호|패스워드|암호|인증\\s*번호|보안\\s*문자|보안\\s*코드|주민\\s*(?:등록\\s*)?번호|카드\\s*번호|유효\\s*기간|계좌\\s*번호|생년\\s*월일)/i;
  var sensitiveCache = new Map();
  // The element a node renders under: its parent, or the host of the open shadow root it sits in.
  function upOf(node) {
    if (node.parentElement) return node.parentElement;
    var p = node.parentNode;
    return p && p.host && p.nodeType === 11 ? p.host : null;
  }
  // The element a node is rendered in: the slot it is assigned to (a shadow tree can wrap it in a sensitive region),
  // else upOf. Sensitivity climbs this way.
  function flatUp(node) { return node.assignedSlot || upOf(node); }
  // A masked or credential-labelled editable region's text never counts (observe() omits it too).
  function sensitiveEl(el) {
    if (sensitiveCache.has(el)) return sensitiveCache.get(el);
    var st = getComputedStyle(el);
    var sec = String(st.getPropertyValue("-webkit-text-security") || "").trim().toLowerCase();
    var editable = el.isContentEditable === true || attr(el, "role") === "textbox";
    var hints = [el.id || "", attr(el, "name") || "", attr(el, "aria-label") || "", attr(el, "placeholder") || "", attr(el, "title") || ""].join(" ");
    var out = (sec !== "" && sec !== "none") || (editable && hintRe.test(hints));
    var up = flatUp(el);
    if (!out && up) out = sensitiveEl(up);
    sensitiveCache.set(el, out);
    return out;
  }
  // Text nodes in rendered order of the composed tree: an open shadow root's tree in place of its host's children
  // (closed roots stay unread, as in observe()). A host's light children render only through the slots they are
  // assigned to, so each slot is expanded in place to its flattened assigned nodes, or to its own fallback children
  // when nothing is assigned. Capped like the rest of the read.
  function forEachText(root, visit) {
    var stack = [root];
    for (var count = 0; stack.length > 0 && count < 50000; count += 1) {
      var node = stack.pop();
      if (node.nodeType === 3) { visit(node); continue; }
      var kids = [];
      var shadow = node.nodeType === 1 ? node.shadowRoot : null;
      var assigned = !shadow && node.nodeType === 1 && node.tagName === "SLOT" && typeof node.assignedNodes === "function" ? node.assignedNodes({ flatten: true }) : null;
      var from = shadow ? shadow.childNodes : assigned && assigned.length > 0 ? assigned : node.childNodes;
      for (var c = 0; c < from.length; c += 1) kids.push(from[c]);
      for (var k = kids.length - 1; k >= 0; k -= 1) stack.push(kids[k]);
    }
  }
  // The document and every open shadow root under it (nested ones too).
  function openRoots() {
    var roots = [document];
    for (var r = 0; r < roots.length && roots.length < 1000; r += 1) {
      var all = roots[r].querySelectorAll("*");
      for (var e = 0; e < all.length && e < 50000; e += 1) if (all[e].shadowRoot) roots.push(all[e].shadowRoot);
    }
    return roots;
  }
  // Whether an element is inside the viewport, by the rule observe() uses for "offscreen". A page that reports no viewport
  // or no geometry cannot be judged, so everything counts as inside.
  function inView(el) {
    if (!(typeof innerWidth === "number" && innerWidth > 0 && innerHeight > 0)) return true;
    var r = el.getBoundingClientRect();
    return typeof r.left !== "number" || typeof r.top !== "number" || boxInView(r);
  }
  // The box of characters [from, to) of a text node, or null when this page has no viewport or geometry to judge by.
  function boxOf(node, from, to) {
    if (!(typeof innerWidth === "number" && innerWidth > 0 && innerHeight > 0) || typeof document.createRange !== "function") return null;
    var range = document.createRange();
    range.setStart(node, from);
    range.setEnd(node, to);
    var r = range.getBoundingClientRect();
    return typeof r.left === "number" && typeof r.top === "number" ? r : null;
  }
  function boxInView(r) { return r === null || (r.right > 0 && r.bottom > 0 && r.left < innerWidth && r.top < innerHeight); }
  // Rendered text outside sensitive regions, inline runs joined as innerText joins them (one space between blocks): the
  // text nodes in order, and { node: null } for the space between two blocks.
  function safeParts(root) {
    var parts = [];
    var lastBlock = null;
    var blockOf = function (el) {
      var cur = el;
      while (cur && cur !== root) {
        var d = getComputedStyle(cur).display;
        if (d !== "inline" && d !== "contents") return cur;
        cur = cur.parentElement;
      }
      return root;
    };
    var shown = new Map();
    forEachText(root, function (node) {
      var parent = upOf(node);
      if (!parent || parent.tagName === "SCRIPT" || parent.tagName === "STYLE" || parent.tagName === "NOSCRIPT") return;
      if (!shown.has(parent)) shown.set(parent, typeof parent.checkVisibility === "function" ? parent.checkVisibility({ visibilityProperty: true }) : true);
      if (!shown.get(parent) || sensitiveEl(parent) || (node.assignedSlot && sensitiveEl(node.assignedSlot))) return;
      var block = blockOf(parent);
      if (lastBlock !== null && block !== lastBlock) parts.push({ node: null, text: " " });
      lastBlock = block;
      parts.push({ node: node, text: node.nodeValue || "" });
    });
    return parts;
  }
  // Whether some occurrence of the needle has a part inside the viewport. Only the occurrences are measured, never the
  // text around them, so a long log costs no more than a short one.
  function needleInView(parts) {
    if (needle === "") return true;
    // The text as norm() writes it, with the part and the offset each character came from.
    var chars = [], partAt = [], offsetAt = [], space = true;
    for (var p = 0; p < parts.length; p += 1) {
      var text = parts[p].text;
      for (var i = 0; i < text.length; i += 1) {
        var blank = text.charAt(i).trim() === "";
        if (blank && space) continue;
        space = blank;
        chars.push(blank ? " " : text.charAt(i));
        partAt.push(p);
        offsetAt.push(i);
      }
    }
    var joined = chars.join("");
    // 0: a part of the occurrence at this index is in view; -1: it is above the viewport; 1: anywhere else outside.
    var placeOf = function (index) {
      var end = index + needle.length - 1, place = null;
      for (var a = index; a <= end;) {
        var b = a;
        while (b < end && partAt[b + 1] === partAt[a]) b += 1;
        var node = parts[partAt[a]].node;
        if (node) {
          var box = boxOf(node, offsetAt[a], offsetAt[b] + 1);
          if (boxInView(box)) return 0;
          if (place === null) place = box.bottom <= 0 ? -1 : 1;
        }
        a = b + 1;
      }
      return place === null ? 1 : place;
    };
    var next = joined.indexOf(needle);
    while (next !== -1) {
      // The occurrences that start in one text node, in order.
      var part = partAt[next], found = [];
      while (next !== -1 && partAt[next] === part) { found.push(next); next = joined.indexOf(needle, next + 1); }
      var from = 0;
      if (found.length > 64) {
        // A text runs down the page, so the first occurrence that is not above the viewport is found by halving.
        var hi = found.length;
        while (from < hi) {
          var mid = (from + hi) >> 1, place = placeOf(found[mid]);
          if (place === 0) return true;
          if (place === -1) from = mid + 1; else hi = mid;
        }
      }
      for (var k = from; k < found.length && k < from + 64; k += 1) if (placeOf(found[k]) === 0) return true;
      // The last one may run on into the next text node.
      if (placeOf(found[found.length - 1]) === 0) return true;
    }
    return false;
  }
  // "yes": in the viewport; "offscreen": only outside it; "no": not on the page.
  function textPlace() {
    var root = document.body || document.documentElement;
    if (!root) return "no";
    var place = "no";
    sensitiveCache = new Map();
    // innerText is the cheap negative, but it leaves out shadow trees: with open shadow roots the walk always runs.
    // A positive is confirmed without the text of sensitive regions.
    var roots = openRoots();
    if (roots.length > 1 || norm(root.innerText || "").indexOf(needle) !== -1) {
      var parts = safeParts(root);
      if (norm(parts.map(function (part) { return part.text; }).join("")).indexOf(needle) !== -1) {
        if (needleInView(parts)) return "yes";
        place = "offscreen";
      }
    }
    for (var r = 0, seen = 0; r < roots.length && seen < 5000; r += 1) {
      var named = roots[r].querySelectorAll("[aria-label],input[type=submit],input[type=button],input[type=reset],img[alt]");
      for (var i = 0; i < named.length && seen < 5000; i += 1, seen += 1) {
        var el = named[i];
        var label = el.tagName === "INPUT" ? el.value : el.tagName === "IMG" ? attr(el, "alt") : attr(el, "aria-label");
        if (label && norm(label).indexOf(needle) !== -1 && visible(el) && !sensitiveEl(el)) {
          if (inView(el)) return "yes";
          place = "offscreen";
        }
      }
    }
    return place;
  }
  function check() {
    var matched;
    if (typeof args.selector === "string") {
      var all;
      try { all = document.querySelectorAll(args.selector); } catch (e) { return { met: false, final: true, selectorMatched: false, reason: "invalid_selector" }; }
      var want = args.state;
      matched = all.length > 0;
      if (!matched) {
        if (want !== "hidden" && want !== "detached") return { met: false, selectorMatched: false, reason: "selector_not_found" };
      } else {
        if (want === "detached") return { met: false, selectorMatched: true, reason: "still_attached" };
        var anyVisible = false;
        var anyState = false;
        for (var k = 0; k < all.length && k < 1000; k += 1) {
          var el = all[k];
          var vis = visible(el);
          if (vis) anyVisible = true;
          if (want === "visible" && !vis) continue;
          if (typeof want === "string" && want !== "visible" && want !== "hidden" && want !== "attached" && !hasState(el, want)) continue;
          if (typeof args.enabled === "boolean" && isEnabled(el) !== args.enabled) continue;
          if (typeof args.checked === "boolean" && isChecked(el) !== args.checked) continue;
          if (typeof args.selected === "boolean" && isSelected(el) !== args.selected) continue;
          anyState = true;
        }
        // hidden: no matching element is visible; every other state: some matching element satisfies all of it.
        if (want === "hidden") {
          if (anyVisible) return { met: false, selectorMatched: true, reason: "still_visible" };
        } else if (!anyState) {
          return { met: false, selectorMatched: true, reason: want === "visible" && !anyVisible ? "not_visible" : "state_mismatch" };
        }
      }
    }
    if (needle !== null) {
      var place = textPlace();
      if (place !== "yes") return { met: false, selectorMatched: matched, reason: place === "offscreen" ? "text_offscreen" : "text_not_found" };
    }
    return { met: true, selectorMatched: matched };
  }
  function fin(r) {
    var out = { met: r.met === true, elapsedMs: Date.now() - started };
    if (typeof r.selectorMatched === "boolean") out.selectorMatched = r.selectorMatched;
    if (!out.met && r.reason) out.reason = r.reason;
    return out;
  }
  // Text that stays outside the viewport ends the wait early: only scrolling shows it, and the caller decides that.
  var offscreenSince = null;
  function settled(r) {
    if (r.reason !== "text_offscreen") { offscreenSince = null; return r.met || r.final === true; }
    if (offscreenSince === null) offscreenSince = Date.now();
    return Date.now() - offscreenSince >= 1500;
  }
  var first = check();
  settled(first);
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
      if (settled(r)) finish(r);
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
    // A document observer does not see inside shadow trees: observe the open roots there now (the poll covers later ones).
    if (needle !== null) {
      var shadowRoots = openRoots();
      for (var o = 1; o < shadowRoots.length; o += 1) mo.observe(shadowRoots[o], { subtree: true, childList: true, attributes: true, characterData: true });
    }
    poll = setInterval(schedule, 100);
    timer = setTimeout(function () { finish(check()); }, Math.min(args.timeoutMs, ${MAX_PAGE_WAIT_MS}));
  });
}`;

const PAGE_WITNESS_FUNCTION = `function (args) {
  var key = "__goat2ActionWitness";
  var hintRe = /(?:passw(?:or)?d|passwd|passcode|secret|token|otp|totp|2fa|mfa|verification[-_ ]?code|security[-_ ]?code|pin[-_ ]?code|cvv|cvc|csc|card[-_ ]?num|credit[-_ ]?card|ssn|social[-_ ]?security|api[-_ ]?key|private[-_ ]?key|비밀\\s*번호|패스워드|암호|인증\\s*번호|보안\\s*문자|보안\\s*코드|주민\\s*(?:등록\\s*)?번호|카드\\s*번호|유효\\s*기간|계좌\\s*번호|생년\\s*월일)/i;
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
    // Only events on the focused element count: an unrelated widget's timer proves nothing about the action.
    var onEvent = function (e) {
      var a = deepActive();
      var path = typeof e.composedPath === "function" ? e.composedPath() : [e.target];
      if (a && path.indexOf(a) !== -1) w.ev += 1;
      notify();
    };
    ["input", "change", "toggle"].forEach(function (type) { document.addEventListener(type, onEvent, true); });
    // The focused field's state when focus arrived: a typed field that got focus during the action compares to it.
    document.addEventListener("focusin", function () {
      var a = deepActive();
      w.snap = a ? { el: a, d: describe(a) } : null;
      notify();
    }, true);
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
  function deepActive() {
    var el = document.activeElement;
    while (el && el.shadowRoot && el.shadowRoot.activeElement) el = el.shadowRoot.activeElement;
    return !el || el === document.body || el === document.documentElement ? null : el;
  }
  function active() {
    var el = deepActive();
    if (!el) return null;
    var out = describe(el);
    if (w.snap && w.snap.el === el) {
      if (typeof w.snap.d.filled === "boolean") out.focusFilled = w.snap.d.filled;
      if (typeof w.snap.d.valueHash === "string") out.focusValueHash = w.snap.d.valueHash;
    }
    return out;
  }
  function describe(el) {
    var getAttr = function (name) { return typeof el.getAttribute === "function" ? (el.getAttribute(name) || "") : ""; };
    var tag = (el.tagName || "").toUpperCase();
    var type = tag === "INPUT" ? String(el.type || getAttr("type") || "text").toLowerCase() : "";
    var plain = { checkbox: 1, radio: 1, button: 1, submit: 1, reset: 1, image: 1, range: 1, color: 1, file: 1 };
    var ac = getAttr("autocomplete").toLowerCase();
    var style = getComputedStyle(el);
    var sec = String(style.getPropertyValue("-webkit-text-security") || "").trim().toLowerCase();
    var hints = [el.name || "", el.id || "", getAttr("aria-label"), getAttr("placeholder"), getAttr("title")];
    if (el.labels) for (var li = 0; li < el.labels.length; li += 1) hints.push(el.labels[li].textContent || "");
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
  "text_offscreen",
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
    ...(typeof obj["focusFilled"] === "boolean" ? { focusFilled: obj["focusFilled"] } : {}),
    ...(hash(obj["focusValueHash"]) ? { focusValueHash: obj["focusValueHash"] } : {}),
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
 * Evidence two witness reads prove for an action: a replaced document, input/change/toggle events on the focused
 * element, or structural DOM mutations on a page that was quiet before the action. type_text never confirms on these
 * side effects: only its field's own value proves the text landed (witnessActiveEvidence).
 */
export function witnessMutationEvidence(op: string, before: PageActionWitness | null | undefined, after: PageActionWitness | null | undefined): ReadonlyArray<string> {
  if (!before || !after) return [];
  if (before.docId !== after.docId) return op === "type_text" ? [] : ["observed:navigation"];
  if (op === "type_text") return [];
  const evidence: string[] = [];
  if (op !== "hover" && after.eventSeq > before.eventSeq) evidence.push("observed:input_event");
  if (after.mutSeq > before.mutSeq && before.quietMs >= WITNESS_QUIET_MS) evidence.push("observed:dom_mutated");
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
  if (b === null) return evidence;
  const focusMoved = a === null || (a.focusId !== undefined && b.focusId !== undefined && a.focusId !== b.focusId);
  if (focusMoved && !typing) evidence.push("observed:focus_changed");
  // Typing into a field focused during the action: its value now against its value when focus arrived.
  if (focusMoved && typing &&
    ((b.focusFilled !== undefined && b.filled !== undefined && b.focusFilled !== b.filled) ||
      (b.focusValueHash !== undefined && b.valueHash !== undefined && b.focusValueHash !== b.valueHash))) {
    evidence.push("observed:value_changed");
  }
  if (!focusMoved && a !== null) {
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

/** Shortest known secret value the overlap check considers; shorter values match ordinary page text. */
const MIN_SECRET_CHARS = 4;

/**
 * Whether a text wait's needle overlaps a known secret value (it is any part of one, however short, or contains one)
 * or matches a redaction rule. Such a wait stays on the masked observe() path: answered in the page, a run of growing
 * guesses would read a secret the page shows one character at a time. null secrets (they could not be read) count as
 * an overlap, so a failed read never opens the page to guesses. Values shorter than observe()'s masking minimum are
 * left out: observe() shows them too.
 */
export function textOverlapsSecret(needle: string, secrets: ReadonlyArray<string> | null, redact: (text: string) => string): boolean {
  const wanted = needle.replace(/\s+/g, " ").trim();
  if (wanted.length === 0) return false;
  if (secrets === null || redact(wanted) !== wanted) return true;
  return secrets.some((raw) => {
    const value = raw.replace(/\s+/g, " ").trim();
    return value.length >= MIN_SECRET_CHARS && (wanted.includes(value) || value.includes(wanted));
  });
}

/** The selector with CSS escapes (\76 alue, \v) decoded, as the selector engine reads it. */
function decodeCssEscapes(selector: string): string {
  return selector
    .replace(/\\([0-9a-f]{1,6})\s?/gi, (_m, hex: string) => {
      const code = Number.parseInt(hex, 16);
      return code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : "\uFFFD";
    })
    .replace(/\\([^\n])/g, "$1");
}

/**
 * Wait selectors that could read an attribute's text back by repeated guesses are refused: partial attribute matches
 * ([data-token^="a"], *=, $=, ~=, |=) and any match on a value attribute. Exact matches such as [data-testid="panel"]
 * stay allowed: one guess at a whole value tells nothing about its parts.
 */
export function waitSelectorReadsAttributeText(selector: string): boolean {
  const decoded = decodeCssEscapes(selector);
  return /[~|^$*]\s*=/.test(decoded) || /\[\s*(?:(?:[\w-]*|\*)\|)?\s*value\s*[\]=~|^$*\s]/i.test(decoded);
}
