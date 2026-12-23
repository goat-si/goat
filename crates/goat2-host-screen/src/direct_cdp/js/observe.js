(function(opts) {

  var REG_KEY = "__goat2_isolated_reg__";
  var reg = globalThis[REG_KEY];
  if (!reg || !(reg.elToId instanceof WeakMap) || !(reg.idToEl instanceof Map)) {
    reg = { elToId: new WeakMap(), idToEl: new Map(), nextId: 1 };
    globalThis[REG_KEY] = reg;
  }
  function getOrAssignId(el) {
    var existing = reg.elToId.get(el);
    if (existing !== undefined) {
      if (!reg.idToEl.has(existing)) {
        reg.idToEl.set(existing, typeof WeakRef === "function" ? new WeakRef(el) : el);
      }
      return existing;
    }
    var id = reg.nextId;
    reg.nextId += 1;
    reg.elToId.set(el, id);
    reg.idToEl.set(id, typeof WeakRef === "function" ? new WeakRef(el) : el);
    return id;
  }
  function lookupId(id) {
    var ref = reg.idToEl.get(id);
    if (!ref) return null;
    var el = typeof WeakRef === "function" && ref instanceof WeakRef ? ref.deref() : ref;
    if (!el || !el.isConnected) {
      reg.idToEl.delete(id);
      if (el) reg.elToId.delete(el);
      return null;
    }
    return el;
  }


  var SENSITIVE_AUTOCOMPLETE = /\b(?:current-password|new-password|one-time-code|cc-number|cc-csc|cc-exp|cc-exp-month|cc-exp-year|cc-name)\b/i;
  var SENSITIVE_HINT = /(?:passw(?:or)?d|passwd|secret|otp|totp|2fa|mfa|verification[-_ ]?code|pin[-_ ]?code|cvv|cvc|card[-_ ]?num|credit[-_ ]?card|ssn|social[-_ ]?security|api[-_ ]?key|access[-_ ]?token|private[-_ ]?key|비밀\s*번호|패스워드|암호|인증\s*번호|보안\s*문자|보안\s*코드|주민\s*(?:등록\s*)?번호|카드\s*번호|유효\s*기간|간편\s*비밀\s*번호|결제\s*비밀\s*번호|계좌\s*번호|생년\s*월일)/i;
  var NON_SENSITIVE_INPUT_TYPES = { checkbox: true, radio: true, button: true, submit: true, reset: true, image: true, range: true, color: true, file: true };
  var CARD_CANDIDATE_RE = /(?:^|[^0-9-])([0-9]{4}(?:[ -][0-9]{4}){3}|[0-9]{4}[ -][0-9]{6}[ -][0-9]{4,5}|[0-9]{13,19})(?![0-9]|-[0-9])/g;
  var CARD_ISSUER_RE = /^(?:4|5[1-5]|2[2-7]|3[47]|3[0689]|6[0-9]|9)/;
  var tracker = globalThis.__goat2_sensitive_tracker__ || null;
  function trackDocument(doc) {
    if (tracker && typeof tracker.ensureDocument === "function") {
      try { tracker.ensureDocument(doc); } catch (_) {}
    }
  }
  trackDocument(document);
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
  function safeReadFieldValue(el, tag) {
    try {
      if (tracker && typeof tracker.readInputValue === "function") return tracker.readInputValue(el);
      if (tag === "INPUT" && nativeInputValueGet) {
        var iv = nativeInputValueGet.call(el);
        return typeof iv === "string" ? iv : "";
      }
      if (tag === "TEXTAREA" && nativeTextareaValueGet) {
        var tv = nativeTextareaValueGet.call(el);
        return typeof tv === "string" ? tv : "";
      }
      return typeof el.value === "string" ? el.value : "";
    } catch (_) {
      return "";
    }
  }

  function passesLuhn(digits) {
    if (digits.length < 13 || digits.length > 19) return false;
    var sum = 0;
    for (var i = 0; i < digits.length; i += 1) {
      var d = digits.charCodeAt(digits.length - 1 - i) - 48;
      if (d < 0 || d > 9) return false;
      if (i % 2 === 1) {
        d *= 2;
        if (d > 9) d -= 9;
      }
      sum += d;
    }
    return sum % 10 === 0;
  }

  function containsLuhnCardNumber(raw) {
    if (!raw || typeof raw !== "string" || raw.length < 13) return false;
    CARD_CANDIDATE_RE.lastIndex = 0;
    var match;
    while ((match = CARD_CANDIDATE_RE.exec(raw)) !== null) {
      var digits = (match[1] || "").replace(/[^0-9]/g, "");
      if (CARD_ISSUER_RE.test(digits) && passesLuhn(digits)) return true;
    }
    return false;
  }

  function isVisible(el, style) {
    if (!style) return false;
    if (style.display === "none" || style.visibility === "hidden" || style.visibility === "collapse") return false;
    if (parseFloat(style.opacity || "1") === 0) return false;
    if (el.hasAttribute("hidden")) return false;
    return true;
  }

  function directText(el) {
    var parts = [];
    for (var i = 0; i < el.childNodes.length; i += 1) {
      var child = el.childNodes[i];
      if (child && child.nodeType === 3) {
        var trimmed = (child.nodeValue || "").replace(/\s+/g, " ").trim();
        if (trimmed) parts.push(trimmed);
      }
    }
    return parts.join(" ").trim();
  }

  function findInRoot(el, id) {
    var rootNode = typeof el.getRootNode === "function" ? el.getRootNode() : frame.doc;
    if (rootNode && typeof rootNode.getElementById === "function") {
      var inRoot = rootNode.getElementById(id);
      if (inRoot) return inRoot;
    }
    return typeof frame.doc.getElementById === "function" ? frame.doc.getElementById(id) : null;
  }

  function allLabelTextsForInput(el) {
    var collected = [];
    var aria = el.getAttribute("aria-label");
    if (aria && aria.trim()) collected.push(aria.trim());
    var labelledBy = el.getAttribute("aria-labelledby");
    if (labelledBy) {
      var ids = labelledBy.trim().split(/\s+/);
      var texts = [];
      for (var i = 0; i < ids.length; i += 1) {
        var ref = findInRoot(el, ids[i]);
        if (ref && ref.textContent) {
          var t = ref.textContent.replace(/\s+/g, " ").trim();
          if (t) texts.push(t);
        }
      }
      if (texts.length > 0) collected.push(texts.join(" "));
    }
    if (el.labels && el.labels.length > 0) {
      var labelTexts = [];
      for (var j = 0; j < el.labels.length; j += 1) {
        var lt = (el.labels[j].textContent || "").replace(/\s+/g, " ").trim();
        if (lt) labelTexts.push(lt);
      }
      if (labelTexts.length > 0) collected.push(labelTexts.join(" "));
    }
    var elId = el.getAttribute("id");
    var rootNode = typeof el.getRootNode === "function" ? el.getRootNode() : frame.doc;
    if (elId && rootNode && typeof rootNode.querySelector === "function") {
      try {
        var escapedId = typeof CSS !== "undefined" && typeof CSS.escape === "function" ? CSS.escape(elId) : elId.replace(/["\\]/g, "\\$&");
        var forLabel = rootNode.querySelector('label[for="' + escapedId + '"]') || (rootNode !== frame.doc && typeof frame.doc.querySelector === "function" ? frame.doc.querySelector('label[for="' + escapedId + '"]') : null);
        if (forLabel && forLabel.textContent) {
          var flt = forLabel.textContent.replace(/\s+/g, " ").trim();
          if (flt) collected.push(flt);
        }
      } catch (e) {}
    }
    if (typeof el.closest === "function") {
      var parentLabel = el.closest("label");
      if (parentLabel && parentLabel.textContent) {
        var plt = parentLabel.textContent.replace(/\s+/g, " ").trim();
        if (plt) collected.push(plt);
      }
    }
    var placeholder = el.getAttribute("placeholder");
    if (placeholder && placeholder.trim()) collected.push(placeholder.trim());
    var title = el.getAttribute("title");
    if (title && title.trim()) collected.push(title.trim());
    return collected;
  }

  function labelForInput(el) {
    var all = allLabelTextsForInput(el);
    return all.length > 0 ? all[0] : "";
  }

  function computeRole(el) {
    var explicit = (el.getAttribute("role") || "").trim();
    if (explicit) return explicit;
    var tag = el.tagName.toUpperCase();
    if (tag === "A" && el.hasAttribute("href")) return "link";
    if (tag === "BUTTON") return "button";
    if (tag === "TEXTAREA") return "textbox";
    if (tag === "SELECT") return el.multiple ? "listbox" : "combobox";
    if (tag === "INPUT") {
      var type = (el.getAttribute("type") || "text").toLowerCase();
      if (type === "checkbox") return "checkbox";
      if (type === "radio") return "radio";
      if (type === "button" || type === "submit" || type === "reset" || type === "file") return "button";
      if (type === "search") return "searchbox";
      if (type === "range") return "slider";
      if (type === "number") return "spinbutton";
      return "textbox";
    }
    if (/^H[1-6]$/.test(tag)) return "heading";
    if (tag === "IMG") return "img";
    if (tag === "CANVAS") return "canvas";
    if (tag === "NAV") return "navigation";
    if (tag === "MAIN") return "main";
    if (tag === "HEADER") return "banner";
    if (tag === "FOOTER") return "contentinfo";
    if (tag === "ASIDE") return "complementary";
    if (tag === "FORM") return "form";
    if (tag === "UL" || tag === "OL") return "list";
    if (tag === "LI") return "listitem";
    if (tag === "TABLE") return "table";
    if (tag === "TR") return "row";
    if (tag === "TD") return "cell";
    if (tag === "TH") return "columnheader";
    if (tag === "DIALOG") return "dialog";
    if (tag === "ARTICLE") return "article";
    if (tag === "SECTION") return "region";
    if (tag === "P") return "paragraph";
    if (tag === "IFRAME") return "iframe";
    if (el.isContentEditable) return "textbox";
    return "generic";
  }

  function fieldInfo(el, style) {
    var tag = el.tagName.toUpperCase();
    var isEditable = el.isContentEditable === true;
    if (tag !== "INPUT" && tag !== "TEXTAREA" && tag !== "SELECT" && !isEditable) {
      return null;
    }
    var type = tag === "INPUT" ? (el.getAttribute("type") || "text").toLowerCase() : "";
    var trackedSensitive = false;
    if (tracker && typeof tracker.isTrackedSensitive === "function") {
      try { trackedSensitive = Boolean(tracker.isTrackedSensitive(el)); } catch (_) {}
    }
    if (!trackedSensitive && tag === "INPUT" && (type === "hidden" || type === "button" || type === "submit" || type === "reset")) {
      return null;
    }
    var kind = "other";
    if (trackedSensitive) kind = "password";
    else if (tag === "TEXTAREA") kind = "textarea";
    else if (tag === "SELECT") kind = "select";
    else if (isEditable && tag !== "INPUT") kind = "contenteditable";
    else if (
      type === "text" || type === "password" || type === "email" || type === "number" ||
      type === "tel" || type === "url" || type === "search" || type === "date" ||
      type === "checkbox" || type === "radio" || type === "range" || type === "file"
    ) {
      kind = type;
    }
    var filled = false;
    var checked = undefined;
    var selected = undefined;
    if (!trackedSensitive && tag === "INPUT" && (type === "checkbox" || type === "radio")) {
      checked = Boolean(el.checked);
      filled = checked;
    } else if (!trackedSensitive && tag === "SELECT") {
      var optsList = Array.from(el.selectedOptions || []);
      selected = optsList.map(function(o) { return (o.label || o.textContent || "").trim(); }).filter(Boolean);
      filled = selected.length > 0;
    } else if (!trackedSensitive && tag === "INPUT" && type === "file") {
      filled = Boolean(el.files && el.files.length > 0);
    } else if (tag === "INPUT" || tag === "TEXTAREA") {
      filled = safeReadFieldValue(el, tag).length > 0;
    } else if (isEditable) {
      filled = ((el.textContent || "").trim().length > 0);
    }

    var rawTextSecurity = style ? (style.getPropertyValue("-webkit-text-security") || style.webkitTextSecurity || "") : "";
    var textSecurity = String(rawTextSecurity).trim().toLowerCase();
    var maskedByCss = textSecurity !== "" && textSecurity !== "none";
    var autocomplete = (tracker && typeof tracker.readAttr === "function" ? tracker.readAttr(el, "autocomplete") : el.getAttribute("autocomplete")) || "";
    var associatedLabels = allLabelTextsForInput(el);
    var hints = [
      el.getAttribute("name") || "",
      el.getAttribute("id") || "",
      el.getAttribute("aria-label") || "",
      el.getAttribute("placeholder") || "",
      el.getAttribute("title") || ""
    ].concat(associatedLabels);
    var excludedControl = !trackedSensitive && tag === "INPUT" && Boolean(NON_SENSITIVE_INPUT_TYPES[type]);
    var rawFieldValue = (tag === "INPUT" || tag === "TEXTAREA")
      ? safeReadFieldValue(el, tag)
      : (isEditable ? (el.textContent || "") : "");
    var sensitive = trackedSensitive;
    if (!sensitive && !excludedControl) {
      sensitive = type === "password" || maskedByCss || SENSITIVE_AUTOCOMPLETE.test(autocomplete);
      if (!sensitive) {
        for (var i = 0; i < hints.length; i += 1) {
          if (hints[i] && SENSITIVE_HINT.test(hints[i])) {
            sensitive = true;
            break;
          }
        }
      }
      if (!sensitive && containsLuhnCardNumber(rawFieldValue)) {
        sensitive = true;
      }
    }

    var state = { kind: kind, filled: filled };
    if (el.required === true || el.getAttribute("aria-required") === "true") state.required = true;
    if (checked !== undefined) state.checked = checked;
    if (selected !== undefined) state.selected = selected;
    if (!sensitive && !trackedSensitive && (kind === "number" || kind === "range") && rawFieldValue.length > 0 && !containsLuhnCardNumber(rawFieldValue)) {
      state.value = rawFieldValue;
    }
    return { field: state, sensitive: sensitive };
  }

  function computeStates(el, rect, style) {
    var states = [];
    if (el.disabled === true || el.getAttribute("aria-disabled") === "true") states.push("disabled");
    if (el.checked === true || el.getAttribute("aria-checked") === "true") states.push("checked");
    if (el.getAttribute("aria-checked") === "mixed" || el.getAttribute("aria-pressed") === "mixed") states.push("mixed");
    var exp = el.getAttribute("aria-expanded");
    if (exp === "true") states.push("expanded");
    else if (exp === "false") states.push("collapsed");
    if (el.getAttribute("aria-pressed") === "true") states.push("pressed");
    if (el.getAttribute("aria-selected") === "true") states.push("selected");
    if (el.readOnly === true || el.hasAttribute("readonly") || el.getAttribute("aria-readonly") === "true") states.push("readonly");
    if (el.required === true || el.hasAttribute("required") || el.getAttribute("aria-required") === "true") states.push("required");
    var inv = el.getAttribute("aria-invalid");
    if (inv && inv !== "false") states.push("invalid");
    if (el.getAttribute("aria-modal") === "true") states.push("modal");
    var cur = el.getAttribute("aria-current");
    if (cur && cur !== "false") states.push("active");
    var rootNode = typeof el.getRootNode === "function" ? el.getRootNode() : frame.doc;
    if (frame.doc.activeElement === el || (rootNode && rootNode.activeElement === el)) states.push("focused");
    if (style && style.cursor === "pointer") states.push("pointer");
    if (rect.width === 0 && rect.height === 0) {
      states.push("offscreen");
    } else {
      var left = frame.x + rect.left * frame.scaleX;
      var top = frame.y + rect.top * frame.scaleY;
      var right = left + rect.width * frame.scaleX;
      var bottom = top + rect.height * frame.scaleY;
      if (right <= frame.clip.left || bottom <= frame.clip.top || left >= frame.clip.right || top >= frame.clip.bottom) {
        states.push("offscreen");
      }
    }
    return states;
  }

  var maxElements = opts.maxElements || 4096;
  // observe({ query }): the role part is matched here, so elements of other roles never leave the page.
  // Name and text are matched only after secret redaction (tabExtraActions.ts filterObservedByQuery):
  // matching raw page text here would tell a caller whether a redacted value contains a guess.
  var query = opts && opts.query && typeof opts.query === "object" ? opts.query : null;
  var qRole = query && typeof query.role === "string" && query.role.trim() ? query.role.trim().toLowerCase() : null;
  function matchesQuery(entry) {
    return qRole === null || String(entry.role || "").toLowerCase().indexOf(qRole) !== -1;
  }
  function numberOpt(value, fallback) {
    return typeof value === "number" && isFinite(value) ? value : fallback;
  }
  var rootFrameId = (opts && typeof opts.frameId === "string" && opts.frameId) ? opts.frameId : "main";
  var MAX_FRAME_DEPTH = 5;
  // The document being walked and where its viewport sits in the tab's viewport: a point p of the
  // document is at (x + p.x * scaleX, y + p.y * scaleY) and shows only inside clip.
  var frame = {
    id: rootFrameId,
    doc: document,
    win: window,
    x: numberOpt(opts.offsetX, 0),
    y: numberOpt(opts.offsetY, 0),
    scaleX: numberOpt(opts.scale, 1),
    scaleY: numberOpt(opts.scale, 1),
    clip: opts.clip || { left: 0, top: 0, right: window.innerWidth || 0, bottom: window.innerHeight || 0 },
    depth: 0
  };
  function tabBounds(rect) {
    return {
      x: Math.round(frame.x + rect.left * frame.scaleX),
      y: Math.round(frame.y + rect.top * frame.scaleY),
      width: Math.round(rect.width * frame.scaleX),
      height: Math.round(rect.height * frame.scaleY)
    };
  }
  // The frame inside a same-origin <iframe> element, or null when none of its document can show.
  function innerFrame(el, style, id, doc, win) {
    var rect = el.getBoundingClientRect();
    if (!el.offsetWidth || !el.offsetHeight) return null;
    var scaleX = rect.width / el.offsetWidth;
    var scaleY = rect.height / el.offsetHeight;
    var padLeft = parseFloat(style.paddingLeft) || 0;
    var padTop = parseFloat(style.paddingTop) || 0;
    var x = frame.x + (rect.left + (el.clientLeft + padLeft) * scaleX) * frame.scaleX;
    var y = frame.y + (rect.top + (el.clientTop + padTop) * scaleY) * frame.scaleY;
    scaleX *= frame.scaleX;
    scaleY *= frame.scaleY;
    var width = (el.clientWidth - padLeft - (parseFloat(style.paddingRight) || 0)) * scaleX;
    var height = (el.clientHeight - padTop - (parseFloat(style.paddingBottom) || 0)) * scaleY;
    if (!(width >= 1 && height >= 1)) return null;
    return {
      id: id,
      doc: doc,
      win: win,
      x: x,
      y: y,
      scaleX: scaleX,
      scaleY: scaleY,
      clip: {
        left: Math.max(frame.clip.left, x),
        top: Math.max(frame.clip.top, y),
        right: Math.min(frame.clip.right, x + width),
        bottom: Math.min(frame.clip.bottom, y + height)
      },
      depth: frame.depth + 1
    };
  }
  var skipInlineIframes = Boolean(opts && opts.skipInlineIframes);
  var elements = [];
  var omittedCap = 0;
  var parentIds = new WeakMap();
  var frames = [{ frameId: rootFrameId, parentFrameId: null, url: location.href }];
  var frameIndex = 1;
  // Frame ids inside a child-frame walk carry that frame's id, so they never repeat the tab's own.
  var framePrefix = rootFrameId === "main" ? "" : rootFrameId + "/";
  var isPdf =
    (typeof document.contentType === "string" && /^application\/(?:x-)?pdf(?:\s*;|$)/i.test(document.contentType.trim())) ||
    Boolean(document.querySelector('embed[type^="application/pdf" i], object[type^="application/pdf" i], embed[type^="application/x-pdf" i], object[type^="application/x-pdf" i]'));

  var root = document.body || document.documentElement;
  if (root) {
    var visitedNodes = new WeakSet();
    var MAX_COMPOSED_DEPTH = 128;

    function composedParentId(node, fallbackParentId) {
      if (fallbackParentId !== null) return fallbackParentId;
      var anc = node.parentElement;
      while (anc) {
        var aid = parentIds.get(anc);
        if (aid !== undefined) return aid;
        anc = anc.parentElement;
      }
      return null;
    }

    function walkComposed(node, parentId, inField, depth, fromSlot) {
      if (!node || depth > MAX_COMPOSED_DEPTH) return;
      if (visitedNodes.has(node)) return;
      visitedNodes.add(node);

      if (node.nodeType === 3) {
        if (!fromSlot || inField) return;
        var slottedText = (node.nodeValue || "").replace(/\s+/g, " ").trim();
        if (!slottedText) return;
        var textBounds = null;
        if (typeof frame.doc.createRange === "function") {
          try {
            var tr = frame.doc.createRange();
            tr.selectNodeContents(node);
            var trect = tr.getBoundingClientRect();
            if (trect.width < 1 && trect.height < 1) return;
            textBounds = tabBounds(trect);
          } catch (e) {}
        }
        var textEntry = {
          frameId: frame.id,
          backendNodeId: getOrAssignId(node),
          parentBackendNodeId: parentId,
          role: "text",
          text: slottedText
        };
        if (textBounds) textEntry.bounds = textBounds;
        if (!matchesQuery(textEntry)) return;
        if (elements.length >= maxElements) {
          omittedCap += 1;
          return;
        }
        elements.push(textEntry);
        return;
      }

      if (node.nodeType === 11) {
        var fragKids = node.childNodes || [];
        for (var fi = 0; fi < fragKids.length; fi += 1) {
          walkComposed(fragKids[fi], parentId, inField, depth + 1, false);
        }
        return;
      }

      if (node.nodeType !== 1) return;
      var current = node;
      var tag = current.tagName.toUpperCase();
      if (tag === "SCRIPT" || tag === "STYLE" || tag === "NOSCRIPT" || tag === "TEMPLATE") {
        return;
      }

      var style = frame.win.getComputedStyle(current);
      if (!isVisible(current, style)) {
        return;
      }

      if (tag === "SLOT" && typeof current.assignedNodes === "function") {
        var assigned = current.assignedNodes({ flatten: true });
        if (assigned && assigned.length > 0) {
          for (var ai = 0; ai < assigned.length; ai += 1) {
            walkComposed(assigned[ai], parentId, inField, depth + 1, true);
          }
          return;
        }
        var fallbackKids = current.childNodes || [];
        for (var si = 0; si < fallbackKids.length; si += 1) {
          walkComposed(fallbackKids[si], parentId, inField, depth + 1, true);
        }
        return;
      }
      var inner = null;
      if (tag === "IFRAME" && !skipInlineIframes) {
        var fid = framePrefix + "frame-" + frameIndex;
        frameIndex += 1;
        var innerDoc = null;
        var innerWin = null;
        var innerUrl = "";
        try {
          innerDoc = current.contentDocument;
          innerWin = innerDoc && innerDoc.defaultView;
          innerUrl = innerWin ? innerWin.location.href : "";
        } catch (e) {
          innerDoc = null;
        }
        var frameEntry = { frameId: fid, parentFrameId: frame.id };
        if (!innerDoc) {
          frameEntry.omitted = "cross_origin";
          // Lets the host find this entry again when it may read the frame through its own session.
          frameEntry.ownerBackendNodeId = getOrAssignId(current);
        } else if (frame.depth >= MAX_FRAME_DEPTH) {
          frameEntry.omitted = "unresolved";
        } else {
          frameEntry.url = innerUrl || current.getAttribute("src") || "about:blank";
          if (innerWin) inner = innerFrame(current, style, fid, innerDoc, innerWin);
        }
        frames.push(frameEntry);
      }

      var role = computeRole(current);
      var fInfo = fieldInfo(current, style);
      var hasShadow = Boolean(current.shadowRoot);
      var ownText = (fInfo || hasShadow) ? "" : directText(current);
      var isInteractive =
        fInfo !== null ||
        role === "button" ||
        role === "link" ||
        role === "heading" ||
        role === "img" ||
        role === "canvas" ||
        role === "checkbox" ||
        role === "radio" ||
        role === "tab" ||
        role === "menuitem" ||
        role === "dialog" ||
        current.hasAttribute("onclick") ||
        current.tabIndex >= 0;

      var nextParentId = parentId;
      var nextInField = inField || fInfo !== null;

      if (isInteractive || ownText) {
        if (!query && elements.length >= maxElements) {
          omittedCap += 1;
        } else {
          var backendNodeId = getOrAssignId(current);
          parentIds.set(current, backendNodeId);
          var parentBackendNodeId = composedParentId(current, parentId);
          var rect = current.getBoundingClientRect();
          var bounds = tabBounds(rect);
          var states = computeStates(current, rect, style);

          var entry = {
            frameId: frame.id,
            backendNodeId: backendNodeId,
            parentBackendNodeId: parentBackendNodeId,
            role: role,
            bounds: bounds
          };
          if (states.length > 0) entry.states = states;
          if (/^H[1-6]$/.test(tag)) entry.level = Number(tag.slice(1));

          if (fInfo) {
            entry.field = fInfo.field;
            if (fInfo.sensitive) {
              entry.sensitive = true;
            } else {
              var fieldLabel = labelForInput(current);
              if (!fieldLabel && fInfo.field.kind === "file") fieldLabel = "Choose File";
              if (fieldLabel) entry.name = fieldLabel;
            }
          } else {
            var name = (current.getAttribute("aria-label") || "").trim();
            if (!name && tag === "IMG") name = (current.getAttribute("alt") || "").trim();
            if (!name && (role === "button" || role === "link" || role === "heading")) {
              var lightText = (current.textContent || "").replace(/\s+/g, " ").trim();
              if (lightText) {
                name = lightText;
              } else if (hasShadow && current.shadowRoot) {
                var srParts = [];
                var srKids = current.shadowRoot.childNodes || [];
                for (var sk = 0; sk < srKids.length; sk += 1) {
                  var sn = srKids[sk];
                  if (sn && sn.nodeType === 1) {
                    var sTag = (sn.tagName || "").toUpperCase();
                    if (sTag === "STYLE" || sTag === "SCRIPT") continue;
                  }
                  var st = sn && sn.textContent ? sn.textContent.replace(/\s+/g, " ").trim() : "";
                  if (st) srParts.push(st);
                }
                name = srParts.join(" ").trim();
              }
            }
            if (name) entry.name = name;
            if (ownText && ownText !== name) entry.text = ownText;
            if (tag === "A" && current.href) entry.href = current.href;
          }

          if (matchesQuery(entry)) {
            if (elements.length >= maxElements) {
              omittedCap += 1;
            } else {
              elements.push(entry);
              nextParentId = backendNodeId;
            }
          }
        }
      }

      if (inner) {
        var outer = frame;
        frame = inner;
        try {
          trackDocument(inner.doc);
          walkComposed(inner.doc.body || inner.doc.documentElement, nextParentId, false, 0, false);
        } catch (e) {
          // The frame's document went away under the walk: report it as unread, never half read.
          frameEntry.omitted = "unresolved";
        } finally {
          frame = outer;
        }
        return;
      }
      if (hasShadow) {
        walkComposed(current.shadowRoot, nextParentId, nextInField, depth + 1, false);
      } else {
        var childEls = current.children || [];
        for (var ci = 0; ci < childEls.length; ci += 1) {
          walkComposed(childEls[ci], nextParentId, nextInField, depth + 1, false);
        }
      }
    }

    walkComposed(root, null, false, 0, false);
  }

  return {
    url: location.href,
    title: document.title || "",
    contentType: isPdf ? "application/pdf" : undefined,
    frames: frames,
    elements: elements,
    omittedCap: omittedCap
  };
})
