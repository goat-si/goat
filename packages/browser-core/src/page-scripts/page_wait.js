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
  // Whether a box or text node is inside the viewport, by the rule observe() uses for "offscreen". A page that reports no
  // viewport or no geometry cannot be judged, so everything counts as inside.
  function inView(node) {
    var w = typeof innerWidth === "number" ? innerWidth : 0;
    var h = typeof innerHeight === "number" ? innerHeight : 0;
    if (!(w > 0 && h > 0)) return true;
    var r;
    if (node.nodeType === 3) {
      if (typeof document.createRange !== "function") return true;
      var range = document.createRange();
      range.selectNodeContents(node);
      r = range.getBoundingClientRect();
    } else r = node.getBoundingClientRect();
    if (typeof r.left !== "number" || typeof r.top !== "number") return true;
    return r.right > 0 && r.bottom > 0 && r.left < w && r.top < h;
  }
  // The part of a text node inside the viewport. A node that is only partly in view (a long paragraph or log) is
  // measured word by word; what is out of view, or past the cap, becomes a mark no needle matches across.
  var measured = 0;
  function shownPart(node) {
    var text = node.nodeValue || "";
    if (!(typeof innerWidth === "number" && innerWidth > 0) || typeof document.createRange !== "function") return text;
    var range = document.createRange();
    range.selectNodeContents(node);
    var all = range.getBoundingClientRect();
    if (typeof all.left !== "number" || (all.left >= 0 && all.top >= 0 && all.right <= innerWidth && all.bottom <= innerHeight)) return text;
    var out = "";
    for (var i = 0; i < text.length;) {
      var start = i;
      while (i < text.length && text.charCodeAt(i) > 32) i += 1;
      if (i > start) {
        measured += 1;
        range.setStart(node, start);
        range.setEnd(node, i);
        var r = range.getBoundingClientRect();
        var inside = measured <= 5000 && r.right > 0 && r.bottom > 0 && r.left < innerWidth && r.top < innerHeight;
        out += inside ? text.slice(start, i) : String.fromCharCode(0xfffc);
      }
      if (i < text.length) { out += text.charAt(i); i += 1; }
    }
    return out;
  }
  // Rendered text outside sensitive regions, inline runs joined as innerText joins them (one space between blocks).
  // onlyInView leaves out the text outside the viewport.
  function safeText(root, onlyInView) {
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
      if (onlyInView && !inView(node)) return;
      var block = blockOf(parent);
      if (lastBlock !== null && block !== lastBlock) parts.push(" ");
      lastBlock = block;
      parts.push(onlyInView ? shownPart(node) : node.nodeValue || "");
    });
    return norm(parts.join(""));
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
    if ((roots.length > 1 || norm(root.innerText || "").indexOf(needle) !== -1) && safeText(root, false).indexOf(needle) !== -1) {
      if (safeText(root, true).indexOf(needle) !== -1) return "yes";
      place = "offscreen";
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
    var tickTimer = null;
    var rafId = null;
    function clearScheduled() {
      if (tickTimer !== null) { clearTimeout(tickTimer); tickTimer = null; }
      if (rafId !== null && typeof cancelAnimationFrame === "function") { cancelAnimationFrame(rafId); rafId = null; }
    }
    function finish(r) {
      if (done) return;
      done = true;
      if (mo) mo.disconnect();
      clearScheduled();
      clearInterval(poll);
      clearTimeout(timer);
      resolve(fin(r));
    }
    function run(t) {
      if (done || t <= ran) return;
      ran = t;
      clearScheduled();
      var r = check();
      if (settled(r)) finish(r);
    }
    function schedule() {
      if (done || token > ran) return;
      token += 1;
      var t = token;
      clearScheduled();
      if (typeof requestAnimationFrame === "function" && document.visibilityState === "visible") {
        rafId = requestAnimationFrame(function () { rafId = null; run(t); });
      }
      tickTimer = setTimeout(function () { tickTimer = null; run(t); }, 16);
    }
    mo = new MutationObserver(schedule);
    mo.observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
    // A document observer does not see inside shadow trees: observe the open roots there now (the poll covers later ones).
    if (needle !== null) {
      var shadowRoots = openRoots();
      for (var o = 1; o < shadowRoots.length; o += 1) mo.observe(shadowRoots[o], { subtree: true, childList: true, attributes: true, characterData: true });
    }
    poll = setInterval(schedule, 100);
    timer = setTimeout(function () { finish(check()); }, Math.min(args.timeoutMs, 120000));
  });
})
