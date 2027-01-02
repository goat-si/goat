((function() {
  var SENSITIVE_AC = /\b(?:current-password|new-password|one-time-code|cc-number|cc-csc|cc-exp|cc-exp-month|cc-exp-year|cc-name)\b/i;
  var SENSITIVE_HINT = /(?:passw(?:or)?d|passwd|secret|otp|totp|2fa|mfa|verification[-_ ]?code|pin[-_ ]?code|cvv|cvc|card[-_ ]?num|credit[-_ ]?card|ssn|social[-_ ]?security|api[-_ ]?key|access[-_ ]?token|private[-_ ]?key|비밀\s*번호|패스워드|암호|인증\s*번호|보안\s*문자|보안\s*코드|주민\s*(?:등록\s*)?번호|카드\s*번호|유효\s*기간|간편\s*비밀\s*번호|결제\s*비밀\s*번호|계좌\s*번호|생년\s*월일|passcode|passphrase|\bpass\b|token|one[-_ ]?time[-_ ]?(?:pass)?code|security[-_ ]?code|csc|보안\s*카드|패스\s*코드|비번|密码|验证码|身份证|银行卡|パスワード|暗証番号|パスコード)/i;
  var EXCLUDED_TYPES = { checkbox: true, radio: true, button: true, submit: true, reset: true, image: true, range: true, color: true, file: true };
  var CARD_RE = /(?:^|[^0-9-])([0-9]{4}(?:[ -][0-9]{4}){3}|[0-9]{4}[ -][0-9]{6}[ -][0-9]{4,5}|[0-9]{13,19})(?![0-9]|-[0-9])/g;
  var ISSUER_RE = /^(?:4|5[1-5]|2[2-7]|3[47]|3[0689]|6[0-9]|9)/;
  var tracker = globalThis.__goat2_sensitive_tracker__ || null;
  if (tracker && typeof tracker.ensureDocument === "function") {
    try { tracker.ensureDocument(document); } catch (_) {}
  }
  var nativeInputValueGet = (function () {
    try {
      var d = typeof HTMLInputElement !== "undefined" ? Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value") : null;
      return d && typeof d.get === "function" ? d.get : null;
    } catch (_) { return null; }
  })();
  var nativeTextareaValueGet = (function () {
    try {
      var d = typeof HTMLTextAreaElement !== "undefined" ? Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value") : null;
      return d && typeof d.get === "function" ? d.get : null;
    } catch (_) { return null; }
  })();
  var nativeGetAttr = typeof Element !== "undefined" && Element.prototype && typeof Element.prototype.getAttribute === "function"
    ? Element.prototype.getAttribute
    : null;
  function safeAttr(el, name) {
    try {
      if (tracker && typeof tracker.readAttr === "function") return tracker.readAttr(el, name) || "";
      if (nativeGetAttr) return nativeGetAttr.call(el, name) || "";
      return el.getAttribute(name) || "";
    } catch (_) { return ""; }
  }
  function safeVal(el, tag) {
    try {
      if (tracker && typeof tracker.readInputValue === "function" && (tag === "INPUT" || tag === "TEXTAREA")) {
        return tracker.readInputValue(el);
      }
      if (tag === "INPUT" && nativeInputValueGet) {
        var iv = nativeInputValueGet.call(el);
        return typeof iv === "string" ? iv : "";
      }
      if (tag === "TEXTAREA" && nativeTextareaValueGet) {
        var tv = nativeTextareaValueGet.call(el);
        return typeof tv === "string" ? tv : "";
      }
      return (tag === "INPUT" || tag === "TEXTAREA") ? (typeof el.value === "string" ? el.value : "") : (el.textContent || "");
    } catch (_) { return ""; }
  }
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
  // False once a value is skipped for its size or the value cap is reached: callers that need every
  // secret refuse instead of trusting a partial list.
  var complete = true;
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
      var ids = lb.trim().split(/\s+/);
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
        var esc = typeof CSS !== "undefined" && typeof CSS.escape === "function" ? CSS.escape(id) : id.replace(/["\\]/g, "\\$&");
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
  function isTrackedSensitive(el) {
    var watcher = globalThis.__goat2_filled_input_watcher__ || null;
    if (watcher && typeof watcher.isFilledSecret === "function" && watcher.isFilledSecret(el)) return true;
    return Boolean(tracker && typeof tracker.isTrackedSensitive === "function" && tracker.isTrackedSensitive(el));
  }
  function isSensitiveField(el, type, val, root, tracked) {
    var style = typeof getComputedStyle === "function" ? getComputedStyle(el) : null;
    var ts = String(style ? (style.getPropertyValue("-webkit-text-security") || style.webkitTextSecurity || "") : "").trim().toLowerCase();
    if (tracked || type === "password" || (ts !== "" && ts !== "none")) return true;
    if (val.length < 3) return false;
    if (SENSITIVE_AC.test(safeAttr(el, "autocomplete"))) return true;
    var hints = collectHints(el, root);
    for (var h = 0; h < hints.length; h += 1) {
      if (hints[h] && SENSITIVE_HINT.test(hints[h])) return true;
    }
    return hasLuhn(val);
  }
  function visitElement(el, root) {
    var tag = el.tagName ? el.tagName.toUpperCase() : "";
    var type = tag === "INPUT" ? (safeAttr(el, "type") || "text").toLowerCase() : "";
    var tracked = isTrackedSensitive(el);
    if (!tracked && tag === "INPUT" && EXCLUDED_TYPES[type]) return true;
    var val = safeVal(el, tag);
    if (!val || !isSensitiveField(el, type, val, root, tracked)) return true;
    if (val.length > MAX_CHARS) { complete = false; return true; }
    if (!seen.has(val) && out.length >= MAX_VALUES) { complete = false; return false; }
    if (!seen.has(val)) { seen.add(val); out.push(val); }
    return true;
  }
  function visitRoot(root) {
    if (!root) return;
    var els = root.querySelectorAll ? root.querySelectorAll('input, textarea, [contenteditable]:not([contenteditable="false"]), [role="textbox"]') : [];
    for (var i = 0; i < els.length; i += 1) {
      try {
        if (!visitElement(els[i], root)) return;
      } catch (_) {
        complete = false;
      }
    }
    var hosts = root.querySelectorAll ? root.querySelectorAll("*") : [];
    for (var k = 0; k < hosts.length && complete; k += 1) {
      if (hosts[k].shadowRoot) visitRoot(hosts[k].shadowRoot);
      var tag2 = String(hosts[k].tagName).toUpperCase();
      if (tag2 === "IFRAME" || tag2 === "FRAME") {
        var doc = null;
        try { doc = hosts[k].contentDocument; } catch (e) { doc = null; }
        if (doc) visitRoot(doc);
      }
    }
  }
  visitRoot(document);
  return { values: out, complete: complete };
}))
