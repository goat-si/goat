(function (args) {
  var started = Date.now();
  function norm(s) { return String(s).replace(/\s+/g, " ").trim(); }
  var needle = typeof args.text === "string" ? norm(args.text) : null;
  function styleOf(el, pseudo) {
    var win = el && el.ownerDocument && el.ownerDocument.defaultView;
    var fn = win && typeof win.getComputedStyle === "function" ? win.getComputedStyle : getComputedStyle;
    return pseudo ? fn(el, pseudo) : fn(el);
  }
  function visible(el) {
    if (!el.isConnected) return false;
    if (typeof el.checkVisibility === "function") {
      if (!el.checkVisibility({ visibilityProperty: true })) return false;
    } else {
      var st = styleOf(el);
      if (st.display === "none" || st.visibility === "hidden" || st.visibility === "collapse") return false;
    }
    var r = el.getBoundingClientRect();
    return r.width > 0 || r.height > 0;
  }
  // The <iframe> around the document an element is in; null in the page itself or inside an isolated OOPIF.
  function hostFrame(el) {
    var win = el && el.ownerDocument && el.ownerDocument !== document ? el.ownerDocument.defaultView : null;
    if (!win) return null;
    try { return win.frameElement || null; } catch (e) { return null; }
  }
  function normalizeHttpOrigin(raw) {
    if (typeof raw !== "string" || !raw) return null;
    try {
      var parsed = new URL(raw, typeof document.baseURI === "string" ? document.baseURI : undefined);
      if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
      return parsed.origin.toLowerCase();
    } catch (e) {
      return null;
    }
  }
  var admittedOrigins = new Set();
  var admittedFrames = [];
  if (Array.isArray(args.admittedOrigins)) {
    for (var ao = 0; ao < args.admittedOrigins.length; ao += 1) {
      var normOrigin = normalizeHttpOrigin(args.admittedOrigins[ao]);
      if (normOrigin) admittedOrigins.add(normOrigin);
    }
  }
  if (Array.isArray(args.admittedFrames)) {
    for (var af = 0; af < args.admittedFrames.length; af += 1) {
      var entry = args.admittedFrames[af];
      if (typeof entry === "string") {
        var entryOrigin = normalizeHttpOrigin(entry);
        if (entryOrigin) admittedOrigins.add(entryOrigin);
      } else if (entry && typeof entry === "object") {
        admittedFrames.push({
          origin: normalizeHttpOrigin(entry.origin || entry.url || entry.src || ""),
          src: typeof entry.src === "string" ? entry.src : typeof entry.url === "string" ? entry.url : null,
          id: typeof entry.id === "string" && entry.id ? entry.id : null,
          name: typeof entry.name === "string" && entry.name ? entry.name : null,
        });
      }
    }
  }
  var pageOrigin = (function () {
    if (typeof window !== "undefined" && typeof window.origin === "string" && window.origin && window.origin !== "null") {
      return window.origin.toLowerCase();
    }
    return document.defaultView && typeof document.defaultView.origin === "string" && document.defaultView.origin !== "null"
      ? document.defaultView.origin.toLowerCase()
      : null;
  })();
  var allowSameOriginFrames = args.allowSameOriginFrames !== false;
  // Enters a child iframe's document when it is accessible and either same-origin (unless host-restricted) or admitted.
  function admittedFrameDoc(frameEl) {
    if (!frameEl || (frameEl.tagName !== "IFRAME" && frameEl.tagName !== "FRAME")) return null;
    var doc = null;
    try { doc = frameEl.contentDocument; } catch (e) { return null; }
    if (!doc) return null;
    var winOrigin = null;
    try {
      var rawOrigin = doc.defaultView && doc.defaultView.origin;
      if (typeof rawOrigin === "string" && rawOrigin && rawOrigin !== "null") winOrigin = rawOrigin.toLowerCase();
    } catch (e) {
      winOrigin = null;
    }
    var docUrl = "";
    try { docUrl = typeof doc.URL === "string" ? doc.URL : ""; } catch (e) { docUrl = ""; }
    var frameSrc = attr(frameEl, "src") || "";
    var frameOrigin = winOrigin || normalizeHttpOrigin(docUrl) || normalizeHttpOrigin(frameSrc);
    if (allowSameOriginFrames && pageOrigin !== null && winOrigin === pageOrigin) return doc;
    if (frameOrigin && admittedOrigins.has(frameOrigin)) return doc;
    for (var i = 0; i < admittedFrames.length; i += 1) {
      var rule = admittedFrames[i];
      if (rule.origin && frameOrigin !== rule.origin) continue;
      if (rule.id && frameEl.id !== rule.id) continue;
      if (rule.name && attr(frameEl, "name") !== rule.name) continue;
      if (rule.src && (docUrl ? docUrl !== rule.src : frameSrc !== rule.src)) continue;
      if (rule.origin || rule.id || rule.name || rule.src) return doc;
    }
    return null;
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
    return el.tagName === "DETAILS" && !/^(none)?$/.test(securityOf(styleOf(el, "::details-content")));
  }
  // A masked or credential-labelled editable region's text never counts (observe() omits it too).
  var SENSITIVE_AUTOCOMPLETE = /^(?:current-password|new-password|one-time-code|cc-(?:number|csc|exp|exp-month|exp-year))$/i;
  var BUTTON_INPUT_TYPE = /^(?:submit|button|reset)$/i;
  function sensitiveEl(el) {
    if (sensitiveCache.has(el)) return sensitiveCache.get(el);
    var st = styleOf(el);
    var sec = securityOf(st);
    var inputType = el.tagName === "INPUT" ? String(attr(el, "type") || "text").trim().toLowerCase() : "";
    var ac = String(attr(el, "autocomplete") || "").trim().toLowerCase();
    var isSecretField = inputType === "password" || (ac !== "" && SENSITIVE_AUTOCOMPLETE.test(ac));
    var editable =
      el.isContentEditable === true ||
      attr(el, "role") === "textbox" ||
      el.tagName === "TEXTAREA" ||
      (el.tagName === "INPUT" && !/^(?:submit|button|reset|checkbox|radio|hidden)$/i.test(inputType));
    var hints = [el.id || "", attr(el, "name") || "", attr(el, "aria-label") || "", attr(el, "placeholder") || "", attr(el, "title") || ""].join(" ");
    var out = isSecretField || (sec !== "" && sec !== "none") || (editable && hintRe.test(hints));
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
  // What a selector matches: elements of the page, else those in open shadow roots and in accessible same-origin
  // or host-admitted cross-origin frames. "hidden" asks about all of them together. partial: the page is too large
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
        var doc = !all[e].shadowRoot && roots[r].frames < 5 ? admittedFrameDoc(all[e]) : null;
        var inside = all[e].shadowRoot || doc;
        if (!inside) continue;
        list.push.apply(list, inside.querySelectorAll(selector));
        roots.push({ root: inside, frames: roots[r].frames + (doc ? 1 : 0) });
      }
    }
    return { list: list, partial: false };
  }
  // The document, open shadow roots, and accessible admitted frame documents under it (nested ones too).
  function accessibleRoots(onlyVisibleFrames) {
    var roots = [{ root: document, doc: document, frames: 0 }];
    var docs = [document];
    var docSet = new Set([document]);
    for (var r = 0; r < roots.length && roots.length < 1000; r += 1) {
      var all = roots[r].root.querySelectorAll("*");
      for (var e = 0; e < all.length && e < 50000 && roots.length < 1000; e += 1) {
        var el = all[e];
        if (el.shadowRoot) roots.push({ root: el.shadowRoot, doc: roots[r].doc, frames: roots[r].frames });
        else if (roots[r].frames < 5) {
          var doc = admittedFrameDoc(el);
          if (doc && !docSet.has(doc) && (!onlyVisibleFrames || shows(el))) {
            docSet.add(doc);
            docs.push(doc);
            roots.push({ root: doc, doc: doc, frames: roots[r].frames + 1 });
          }
        }
      }
    }
    return { roots: roots, docs: docs };
  }
  var oopifClip = args.clip && typeof args.clip === "object" && typeof args.clip.left === "number" && typeof args.clip.top === "number" && typeof args.clip.right === "number" && typeof args.clip.bottom === "number" ? args.clip : null;
  var oopifScale = typeof args.scale === "number" && args.scale > 0 ? args.scale : 1;
  var oopifOffsetX = typeof args.offsetX === "number" ? args.offsetX : 0;
  var oopifOffsetY = typeof args.offsetY === "number" ? args.offsetY : 0;
  function hasViewport(doc) {
    if (oopifClip) return true;
    var win = doc && doc !== document ? doc.defaultView : null;
    if (win) return typeof win.innerWidth === "number" && win.innerWidth > 0 && typeof win.innerHeight === "number" && win.innerHeight > 0;
    return typeof innerWidth === "number" && innerWidth > 0 && innerHeight > 0;
  }
  function mapFrameBox(box, frame) {
    var fr = frame.getBoundingClientRect();
    if (typeof fr.left !== "number" || typeof fr.top !== "number") return null;
    var fstyle = styleOf(frame);
    var sx = typeof frame.offsetWidth === "number" && frame.offsetWidth > 0 ? fr.width / frame.offsetWidth : 1;
    var sy = typeof frame.offsetHeight === "number" && frame.offsetHeight > 0 ? fr.height / frame.offsetHeight : 1;
    var padL = parseFloat(fstyle.paddingLeft) || 0, padT = parseFloat(fstyle.paddingTop) || 0;
    var padR = parseFloat(fstyle.paddingRight) || 0, padB = parseFloat(fstyle.paddingBottom) || 0;
    var ox = fr.left + ((typeof frame.clientLeft === "number" ? frame.clientLeft : 0) + padL) * sx;
    var oy = fr.top + ((typeof frame.clientTop === "number" ? frame.clientTop : 0) + padT) * sy;
    var out = { left: ox + box.left * sx, top: oy + box.top * sy, right: ox + box.right * sx, bottom: oy + box.bottom * sy };
    if (typeof frame.clientWidth === "number" && frame.clientWidth > 0 && typeof frame.clientHeight === "number" && frame.clientHeight > 0) {
      out.left = Math.max(out.left, ox);
      out.top = Math.max(out.top, oy);
      out.right = Math.min(out.right, ox + (frame.clientWidth - padL - padR) * sx);
      out.bottom = Math.min(out.bottom, oy + (frame.clientHeight - padT - padB) * sy);
    }
    return out;
  }
  // Maps a rect from a document's viewport into top-window coordinates (or OOPIF clip space) and tests intersection.
  function boxInView(r, doc) {
    if (r === null) return true;
    var box = { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
    var curDoc = doc || document;
    for (var depth = 0; curDoc && curDoc !== document && depth < 8; depth += 1) {
      var win = curDoc.defaultView;
      if (win && typeof win.innerWidth === "number" && win.innerWidth > 0 && typeof win.innerHeight === "number" && win.innerHeight > 0) {
        box.left = Math.max(box.left, 0); box.top = Math.max(box.top, 0);
        box.right = Math.min(box.right, win.innerWidth); box.bottom = Math.min(box.bottom, win.innerHeight);
        if (box.right <= box.left || box.bottom <= box.top) return false;
      }
      var frame = null;
      try { frame = win ? win.frameElement : null; } catch (e) { frame = null; }
      if (!frame) break;
      var mapped = mapFrameBox(box, frame);
      if (!mapped) break;
      if (mapped.right <= mapped.left || mapped.bottom <= mapped.top) return false;
      box = mapped;
      curDoc = frame.ownerDocument;
    }
    if (oopifClip) {
      var sl = oopifOffsetX + box.left * oopifScale, sr = oopifOffsetX + box.right * oopifScale;
      var st = oopifOffsetY + box.top * oopifScale, sb = oopifOffsetY + box.bottom * oopifScale;
      return sr > oopifClip.left && sb > oopifClip.top && sl < oopifClip.right && st < oopifClip.bottom;
    }
    if (!(typeof innerWidth === "number" && innerWidth > 0 && innerHeight > 0)) return true;
    return box.right > 0 && box.bottom > 0 && box.left < innerWidth && box.top < innerHeight;
  }
  // Whether an element is inside the viewport, by the rule observe() uses for "offscreen". A page that reports no viewport
  // or no geometry cannot be judged, so everything counts as inside.
  function inView(el) {
    var doc = (el && el.ownerDocument) || document;
    if (!hasViewport(doc)) return true;
    var r = el.getBoundingClientRect();
    return typeof r.left !== "number" || typeof r.top !== "number" || boxInView(r, doc);
  }
  // The box of characters [from, to) of a text node, or null when this page has no viewport or geometry to judge by.
  function boxOf(node, from, to) {
    var doc = (node && node.ownerDocument) || document;
    if (!hasViewport(doc) || typeof doc.createRange !== "function") return null;
    var range = doc.createRange();
    range.setStart(node, from);
    range.setEnd(node, to);
    var r = range.getBoundingClientRect();
    return typeof r.left === "number" && typeof r.top === "number" ? r : null;
  }
  // Rendered text outside sensitive regions, inline runs joined as innerText joins them (one space between blocks): the
  // text nodes in order, and { node: null } for the space between two blocks.
  function safeParts(root) {
    var parts = [];
    var lastBlock = null;
    var blockOf = function (el) {
      var cur = el;
      while (cur && cur !== root) {
        var d = styleOf(cur).display;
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
  function needleInView(parts, doc) {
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
          if (boxInView(box, doc)) return 0;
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
    var found = accessibleRoots(true);
    var roots = found.roots;
    var docs = found.docs;
    for (var d = 0; d < docs.length; d += 1) {
      var doc = docs[d];
      var docRoot = doc.body || doc.documentElement;
      if (!docRoot) continue;
      var hasShadow = roots.some(function (item) { return item.doc === doc && item.root !== doc; });
      if (hasShadow || norm(docRoot.innerText || "").indexOf(needle) !== -1) {
        var parts = safeParts(docRoot);
        if (norm(parts.map(function (part) { return part.text; }).join("")).indexOf(needle) !== -1) {
          if (needleInView(parts, doc)) return "yes";
          place = "offscreen";
        }
      }
    }
    for (var r = 0, seen = 0; r < roots.length && seen < 5000; r += 1) {
      var named = roots[r].root.querySelectorAll("[aria-label],input[type=submit],input[type=button],input[type=reset],img[alt]");
      for (var i = 0; i < named.length && seen < 5000; i += 1, seen += 1) {
        var el = named[i];
        if (!shows(el) || sensitiveEl(el)) continue;
        var isButtonInput = el.tagName === "INPUT" && BUTTON_INPUT_TYPE.test(attr(el, "type") || "");
        var label = isButtonInput ? el.value : el.tagName === "IMG" ? attr(el, "alt") : attr(el, "aria-label");
        if (label && norm(label).indexOf(needle) !== -1) {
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
    // A document observer does not see inside shadow trees or child frames: observe accessible roots now (poll covers later ones).
    var extraRoots = accessibleRoots(false).roots;
    for (var o = 1; o < extraRoots.length; o += 1) {
      try { mo.observe(extraRoots[o].root, { subtree: true, childList: true, attributes: true, characterData: true }); } catch (e) {}
    }
    poll = setInterval(schedule, 100);
    timer = setTimeout(function () { finish(check()); }, Math.min(args.timeoutMs, 120000));
  });
})
