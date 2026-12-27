(function (args) {
  var key = "__goat2ActionWitness";
  var hintRe = /(?:passw(?:or)?d|passwd|passcode|secret|token|otp|totp|2fa|mfa|verification[-_ ]?code|security[-_ ]?code|pin[-_ ]?code|cvv|cvc|csc|card[-_ ]?num|credit[-_ ]?card|ssn|social[-_ ]?security|api[-_ ]?key|private[-_ ]?key|비밀\s*번호|패스워드|암호|인증\s*번호|보안\s*문자|보안\s*코드|주민\s*(?:등록\s*)?번호|카드\s*번호|유효\s*기간|계좌\s*번호|생년\s*월일)/i;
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
    var timer = null;
    var wakeTimer = null;
    var finish = function () {
      if (done) return;
      done = true;
      if (timer !== null) { clearTimeout(timer); timer = null; }
      if (wakeTimer !== null) { clearTimeout(wakeTimer); wakeTimer = null; }
      var idx = w.wake.indexOf(onWake);
      if (idx !== -1) w.wake.splice(idx, 1);
      resolve(read());
    };
    var onWake = function () {
      if (done) return;
      if (timer !== null) { clearTimeout(timer); timer = null; }
      if (wakeTimer === null) wakeTimer = setTimeout(finish, 0);
    };
    timer = setTimeout(finish, settle);
    // One task after the first change lets the rest of that update land before the read.
    w.wake.push(onWake);
  });
})
