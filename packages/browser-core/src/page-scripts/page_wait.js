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
  // The <iframe> around the document an element is in; null in the page itself.
  function hostFrame(el) {
    var win = el.ownerDocument && el.ownerDocument !== document ? el.ownerDocument.defaultView : null;
    return win ? win.frameElement : null;
  }
  // An element of a frame shows only while every frame around it does.
  function shows(el) {
    for (var at = el; at; at = hostFrame(at)) if (!visible(at)) return false;
    return true;
  }
  // A frame that lost the focus still names its last focused element, so each frame around must have it too.
  function hasFocus(el) {
    for (var at = el; at; at = hostFrame(at)) if (at.getRootNode().activeElement !== at) return false;
    return true;
  }
  function attr(el, name) { return typeof el.getAttribute === "function" ? el.getAttribute(name) : null; }
  // A label stands for the control that the page hides, as in observe().
  function used(el) {
    var control = el.tagName === "LABEL" ? el.control : null;
    return control && !control.checkVisibility({ visibilityProperty: true }) ? control : el;
  }
  function isEnabled(label) { var el = used(label); return !(Element.prototype.matches.call(el, ":disabled") || attr(el, "aria-disabled") === "true"); }
  function isChecked(label) { var el = used(label); return el.checked === true || attr(el, "aria-checked") === "true"; }
  function isSelected(el) { return el.selected === true || attr(el, "aria-selected") === "true"; }
  function hasState(el, name) {
    if (name === "enabled") return isEnabled(el);
    if (name === "disabled") return !isEnabled(el);
    if (name === "checked") return isChecked(el);
    if (name === "selected") return isSelected(el);
    if (name === "focused") return hasFocus(el);
    if (name === "expanded") return attr(el, "aria-expanded") === "true" || el.open === true;
    if (name === "collapsed") return attr(el, "aria-expanded") === "false";
    if (name === "pressed") return attr(el, "aria-pressed") === "true";
    if (name === "editable") return el.isContentEditable === true || ((el.tagName === "INPUT" || el.tagName === "TEXTAREA") && !el.readOnly && !el.disabled);
    return false;
  }
  var hintRe = /(?:passw(?:or)?d|passwd|secret|otp|totp|2fa|mfa|verification[-_ ]?code|pin[-_ ]?code|cvv|cvc|card[-_ ]?num|credit[-_ ]?card|ssn|social[-_ ]?security|api[-_ ]?key|access[-_ ]?token|private[-_ ]?key|비밀\s*번호|패스워드|암호|인증\s*번호|보안\s*문자|보안\s*코드|주민\s*(?:등록\s*)?번호|카드\s*번호|유효\s*기간|간편\s*비밀\s*번호|결제\s*비밀\s*번호|계좌\s*번호|생년\s*월일|passcode|passphrase|\bpass\b|token|one[-_ ]?time[-_ ]?(?:pass)?code|security[-_ ]?code|csc|보안\s*카드|패스\s*코드|비번|密码|验证码|身份证|银行卡|パスワード|暗証番号|パスコード)/i;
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
  function securityOf(style) { return String(style.getPropertyValue("-webkit-text-security") || "").trim().toLowerCase(); }
  // Text right in a <details> is drawn by its content part, which can show dots of its own.
  function dottedDetails(el) {
    return el.tagName === "DETAILS" && !/^(none)?$/.test(securityOf(getComputedStyle(el, "::details-content")));
  }
  // A masked or credential-labelled editable region's text never counts (observe() omits it too).
  function sensitiveEl(el) {
    if (sensitiveCache.has(el)) return sensitiveCache.get(el);
    var st = getComputedStyle(el);
    var sec = securityOf(st);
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
  // What a selector matches: elements of the page, else those in open shadow roots and in frames of the page's own
  // origin, as query_selector.js finds them. "hidden" asks about all of them together. partial: the page is too large
  // to look at every element, so what was not found may still be there.
  function matchesOf(selector, want) {
    var list = Array.from(document.querySelectorAll(selector));
    if (list.length > 0 && (want !== "hidden" || list.some(shows))) return { list: list, partial: false };
    var roots = [{ root: document, frames: 0 }];
    for (var r = 0, looked = 0; r < roots.length; r += 1) {
      var all = roots[r].root.querySelectorAll("*");
      for (var e = 0; e < all.length; e += 1) {
        looked += 1;
        if (looked > 200000) return { list: list, partial: true };
        var doc = null;
        if (!all[e].shadowRoot && (all[e].tagName === "IFRAME" || all[e].tagName === "FRAME") && roots[r].frames < 5) {
          try { doc = all[e].contentDocument; } catch (err) { doc = null; }
          if (doc && !(doc.defaultView && doc.defaultView.origin === window.origin)) doc = null;
        }
        var inside = all[e].shadowRoot || doc;
        if (!inside) continue;
        list.push.apply(list, inside.querySelectorAll(selector));
        roots.push({ root: inside, frames: roots[r].frames + (doc ? 1 : 0) });
      }
    }
    return { list: list, partial: false };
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
      if (!shown.get(parent) || sensitiveEl(parent) || dottedDetails(parent) || (node.assignedSlot && sensitiveEl(node.assignedSlot))) return;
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
      var want = args.state;
      var found;
      try { found = matchesOf(args.selector, want); } catch (e) { return { met: false, final: true, selectorMatched: false, reason: "invalid_selector" }; }
      var all = found.list;
      matched = all.length > 0;
      if (found.partial && (want === "hidden" || (want === "detached" && !matched))) return { met: false, selectorMatched: matched, reason: "state_mismatch" };
      if (!matched) {
        if (want !== "hidden" && want !== "detached") return { met: false, selectorMatched: false, reason: "selector_not_found" };
      } else {
        if (want === "detached") return { met: false, selectorMatched: true, reason: "still_attached" };
        var anyVisible = false;
        var anyState = false;
        for (var k = 0; k < all.length && k < 1000; k += 1) {
          var el = all[k];
          var vis = shows(el);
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
    // A document observer does not see inside shadow trees: observe the open roots there now (the poll covers later ones and frames).
    var shadowRoots = openRoots();
    for (var o = 1; o < shadowRoots.length; o += 1) mo.observe(shadowRoots[o], { subtree: true, childList: true, attributes: true, characterData: true });
    poll = setInterval(schedule, 100);
    timer = setTimeout(function () { finish(check()); }, Math.min(args.timeoutMs, 120000));
  });
})
