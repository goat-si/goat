(function (args) {
  var started = Date.now();
  function norm(s) { return String(s).replace(/\s+/g, " ").trim(); }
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
  var hintRe = /(?:passw(?:or)?d|passwd|passcode|secret|token|otp|totp|2fa|mfa|verification[-_ ]?code|security[-_ ]?code|pin[-_ ]?code|cvv|cvc|csc|card[-_ ]?num|credit[-_ ]?card|ssn|social[-_ ]?security|api[-_ ]?key|private[-_ ]?key|비밀\s*번호|패스워드|암호|인증\s*번호|보안\s*문자|보안\s*코드|주민\s*(?:등록\s*)?번호|카드\s*번호|유효\s*기간|계좌\s*번호|생년\s*월일)/i;
  var sensitiveCache = new Map();
  // A masked or credential-labelled editable region's text never counts (observe() omits it too).
  function sensitiveEl(el) {
    if (sensitiveCache.has(el)) return sensitiveCache.get(el);
    var st = getComputedStyle(el);
    var sec = String(st.getPropertyValue("-webkit-text-security") || "").trim().toLowerCase();
    var editable = el.isContentEditable === true || attr(el, "role") === "textbox";
    var hints = [el.id || "", attr(el, "name") || "", attr(el, "aria-label") || "", attr(el, "placeholder") || "", attr(el, "title") || ""].join(" ");
    var out = (sec !== "" && sec !== "none") || (editable && hintRe.test(hints));
    if (!out && el.parentElement) out = sensitiveEl(el.parentElement);
    sensitiveCache.set(el, out);
    return out;
  }
  // Rendered text outside sensitive regions, inline runs joined as innerText joins them (one space between blocks).
  function safeText(root) {
    var walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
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
    for (var node = walker.nextNode(), count = 0; node && count < 50000; node = walker.nextNode(), count += 1) {
      var parent = node.parentElement;
      if (!parent || parent.tagName === "SCRIPT" || parent.tagName === "STYLE" || parent.tagName === "NOSCRIPT") continue;
      if (!shown.has(parent)) shown.set(parent, typeof parent.checkVisibility === "function" ? parent.checkVisibility({ visibilityProperty: true }) : true);
      if (!shown.get(parent) || sensitiveEl(parent)) continue;
      var block = blockOf(parent);
      if (lastBlock !== null && block !== lastBlock) parts.push(" ");
      lastBlock = block;
      parts.push(node.nodeValue || "");
    }
    return norm(parts.join(""));
  }
  function textPresent() {
    var root = document.body || document.documentElement;
    if (!root) return false;
    sensitiveCache = new Map();
    // innerText is the cheap negative; a positive is confirmed without the text of sensitive regions.
    if (norm(root.innerText || "").indexOf(needle) !== -1 && safeText(root).indexOf(needle) !== -1) return true;
    var named = document.querySelectorAll("[aria-label],input[type=submit],input[type=button],input[type=reset],img[alt]");
    for (var i = 0; i < named.length && i < 5000; i += 1) {
      var el = named[i];
      var label = el.tagName === "INPUT" ? el.value : el.tagName === "IMG" ? attr(el, "alt") : attr(el, "aria-label");
      if (label && norm(label).indexOf(needle) !== -1 && visible(el) && !sensitiveEl(el)) return true;
    }
    return false;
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
    timer = setTimeout(function () { finish(check()); }, Math.min(args.timeoutMs, 120000));
  });
})
