// Self-contained browser-side JS snippets evaluated inside Playwright pages via CDP Isolated World.
// Kept as plain script strings so apps/browser-helper compiles cleanly with Node-only TS types.

const REGISTRY_PRELUDE = `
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
`;

/**
 * Walks the document in DOM order, assigns persistent per-document backendNodeIds stored in an
 * isolated-world WeakMap/Map registry (without mutating DOM attributes or exposing main-world state),
 * masks sensitive fields, and never reads raw text values from text-entry controls.
 */
/** observe({ query }): the fields an element must all match (case-insensitive substrings). */
export interface DomObserveQuery {
  readonly text?: string;
  readonly role?: string;
  readonly name?: string;
}

export const DOM_OBSERVE_SCRIPT = `(function(opts) {
${REGISTRY_PRELUDE}

  var SENSITIVE_AUTOCOMPLETE = /\\b(?:current-password|new-password|one-time-code|cc-number|cc-csc|cc-exp|cc-exp-month|cc-exp-year|cc-name)\\b/i;
  var SENSITIVE_HINT = /(?:passw(?:or)?d|passwd|secret|otp|totp|2fa|mfa|verification[-_ ]?code|pin[-_ ]?code|cvv|cvc|card[-_ ]?num|credit[-_ ]?card|ssn|social[-_ ]?security|api[-_ ]?key|access[-_ ]?token|private[-_ ]?key|비밀\\s*번호|패스워드|암호|인증\\s*번호|보안\\s*문자|보안\\s*코드|주민\\s*(?:등록\\s*)?번호|카드\\s*번호|유효\\s*기간|간편\\s*비밀\\s*번호|결제\\s*비밀\\s*번호|계좌\\s*번호|생년\\s*월일)/i;
  var NON_SENSITIVE_INPUT_TYPES = { checkbox: true, radio: true, button: true, submit: true, reset: true, image: true, range: true, color: true, file: true };
  var CARD_CANDIDATE_RE = /(?:^|[^0-9-])([0-9]{4}(?:[ -][0-9]{4}){3}|[0-9]{4}[ -][0-9]{6}[ -][0-9]{4,5}|[0-9]{13,19})(?![0-9]|-[0-9])/g;
  var CARD_ISSUER_RE = /^(?:4|5[1-5]|2[2-7]|3[47]|3[0689]|6[0-9]|9)/;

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
        var trimmed = (child.nodeValue || "").replace(/\\s+/g, " ").trim();
        if (trimmed) parts.push(trimmed);
      }
    }
    return parts.join(" ").trim();
  }

  function allLabelTextsForInput(el) {
    var collected = [];
    var aria = el.getAttribute("aria-label");
    if (aria && aria.trim()) collected.push(aria.trim());
    var labelledBy = el.getAttribute("aria-labelledby");
    if (labelledBy) {
      var ids = labelledBy.trim().split(/\\s+/);
      var texts = [];
      for (var i = 0; i < ids.length; i += 1) {
        var ref = document.getElementById(ids[i]);
        if (ref && ref.textContent) {
          var t = ref.textContent.replace(/\\s+/g, " ").trim();
          if (t) texts.push(t);
        }
      }
      if (texts.length > 0) collected.push(texts.join(" "));
    }
    if (el.labels && el.labels.length > 0) {
      var labelTexts = [];
      for (var j = 0; j < el.labels.length; j += 1) {
        var lt = (el.labels[j].textContent || "").replace(/\\s+/g, " ").trim();
        if (lt) labelTexts.push(lt);
      }
      if (labelTexts.length > 0) collected.push(labelTexts.join(" "));
    }
    var elId = el.getAttribute("id");
    if (elId && typeof document.querySelector === "function") {
      try {
        var escapedId = typeof CSS !== "undefined" && typeof CSS.escape === "function" ? CSS.escape(elId) : elId.replace(/["\\\\]/g, "\\\\$&");
        var forLabel = document.querySelector('label[for="' + escapedId + '"]');
        if (forLabel && forLabel.textContent) {
          var flt = forLabel.textContent.replace(/\\s+/g, " ").trim();
          if (flt) collected.push(flt);
        }
      } catch (e) {}
    }
    if (typeof el.closest === "function") {
      var parentLabel = el.closest("label");
      if (parentLabel && parentLabel.textContent) {
        var plt = parentLabel.textContent.replace(/\\s+/g, " ").trim();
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
    if (tag === "INPUT" && (type === "hidden" || type === "button" || type === "submit" || type === "reset")) {
      return null;
    }
    var kind = "other";
    if (tag === "TEXTAREA") kind = "textarea";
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
    if (tag === "INPUT" && (type === "checkbox" || type === "radio")) {
      checked = Boolean(el.checked);
      filled = checked;
    } else if (tag === "SELECT") {
      var optsList = Array.from(el.selectedOptions || []);
      selected = optsList.map(function(o) { return (o.label || o.textContent || "").trim(); }).filter(Boolean);
      filled = selected.length > 0;
    } else if (tag === "INPUT" && type === "file") {
      filled = Boolean(el.files && el.files.length > 0);
    } else if (tag === "INPUT" || tag === "TEXTAREA") {
      filled = typeof el.value === "string" && el.value.length > 0;
    } else if (isEditable) {
      filled = ((el.textContent || "").trim().length > 0);
    }

    var rawTextSecurity = style ? (style.getPropertyValue("-webkit-text-security") || style.webkitTextSecurity || "") : "";
    var textSecurity = String(rawTextSecurity).trim().toLowerCase();
    var maskedByCss = textSecurity !== "" && textSecurity !== "none";
    var autocomplete = el.getAttribute("autocomplete") || "";
    var associatedLabels = allLabelTextsForInput(el);
    var hints = [
      el.getAttribute("name") || "",
      el.getAttribute("id") || "",
      el.getAttribute("aria-label") || "",
      el.getAttribute("placeholder") || "",
      el.getAttribute("title") || ""
    ].concat(associatedLabels);
    var excludedControl = tag === "INPUT" && Boolean(NON_SENSITIVE_INPUT_TYPES[type]);
    var sensitive = false;
    if (!excludedControl) {
      sensitive = type === "password" || maskedByCss || SENSITIVE_AUTOCOMPLETE.test(autocomplete);
      if (!sensitive) {
        for (var i = 0; i < hints.length; i += 1) {
          if (hints[i] && SENSITIVE_HINT.test(hints[i])) {
            sensitive = true;
            break;
          }
        }
      }
      if (!sensitive) {
        var rawFieldValue = (tag === "INPUT" || tag === "TEXTAREA")
          ? (typeof el.value === "string" ? el.value : "")
          : (isEditable ? (el.textContent || "") : "");
        if (containsLuhnCardNumber(rawFieldValue)) {
          sensitive = true;
        }
      }
    }

    var state = { kind: kind, filled: filled };
    if (el.required === true || el.getAttribute("aria-required") === "true") state.required = true;
    if (checked !== undefined) state.checked = checked;
    if (selected !== undefined) state.selected = selected;
    return { field: state, sensitive: sensitive };
  }

  function computeStates(el, rect, style) {
    var states = [];
    if (el.disabled === true || el.getAttribute("aria-disabled") === "true") states.push("disabled");
    if (el.checked === true || el.getAttribute("aria-checked") === "true") states.push("checked");
    if (el.getAttribute("aria-checked") === "mixed") states.push("mixed");
    if (el.getAttribute("aria-expanded") === "true") states.push("expanded");
    if (el.getAttribute("aria-pressed") === "true") states.push("pressed");
    if (el.getAttribute("aria-selected") === "true") states.push("selected");
    if (document.activeElement === el) states.push("focused");
    if (style && style.cursor === "pointer") states.push("pointer");
    var vw = window.innerWidth || 0;
    var vh = window.innerHeight || 0;
    if (rect.width === 0 && rect.height === 0) {
      states.push("offscreen");
    } else if (rect.right <= 0 || rect.bottom <= 0 || rect.left >= vw || rect.top >= vh) {
      states.push("offscreen");
    }
    return states;
  }

  var maxElements = opts.maxElements || 4096;
  // observe({ query }): every given field must match (case-insensitive substring); filtered here so
  // elements that do not match never leave the page.
  var query = opts && opts.query && typeof opts.query === "object" ? opts.query : null;
  function queryPart(v) { return typeof v === "string" && v.trim() ? v.trim().toLowerCase() : null; }
  var qText = query ? queryPart(query.text) : null;
  var qRole = query ? queryPart(query.role) : null;
  var qName = query ? queryPart(query.name) : null;
  function matchesQuery(entry) {
    if (!query) return true;
    if (qRole !== null && String(entry.role || "").toLowerCase().indexOf(qRole) === -1) return false;
    if (qName !== null && String(entry.name || "").toLowerCase().indexOf(qName) === -1) return false;
    if (qText !== null && (String(entry.name || "") + " " + String(entry.text || "")).toLowerCase().indexOf(qText) === -1) return false;
    return true;
  }
  var currentFrameId = (opts && typeof opts.frameId === "string" && opts.frameId) ? opts.frameId : "main";
  var offsetX = (opts && typeof opts.offsetX === "number" && isFinite(opts.offsetX)) ? opts.offsetX : 0;
  var offsetY = (opts && typeof opts.offsetY === "number" && isFinite(opts.offsetY)) ? opts.offsetY : 0;
  var skipInlineIframes = Boolean(opts && opts.skipInlineIframes);
  var elements = [];
  var omittedCap = 0;
  var parentIds = new WeakMap();
  var frames = [{ frameId: currentFrameId, parentFrameId: null, url: location.href }];
  var frameIndex = 1;
  var isPdf =
    (typeof document.contentType === "string" && /^application\\/(?:pdf|x-google-chrome-pdf)(?:\\s*;|$)/i.test(document.contentType.trim())) ||
    Boolean(document.querySelector('embed[type^="application/pdf" i], object[type^="application/pdf" i], embed[type^="application/x-google-chrome-pdf" i], object[type^="application/x-google-chrome-pdf" i]'));

  var root = document.body || document.documentElement;
  if (root) {
    var walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
    var current = root;
    while (current) {
      var tag = current.tagName.toUpperCase();
      if (tag === "SCRIPT" || tag === "STYLE" || tag === "NOSCRIPT" || tag === "TEMPLATE") {
        current = walker.nextNode();
        continue;
      }
      var style = window.getComputedStyle(current);
      if (!isVisible(current, style)) {
        current = walker.nextNode();
        continue;
      }
      if (tag === "IFRAME" && !skipInlineIframes) {
        var fid = "frame-" + frameIndex;
        frameIndex += 1;
        var src = current.getAttribute("src") || "";
        var sameOrigin = false;
        try {
          sameOrigin = Boolean(current.contentDocument);
        } catch (e) {
          sameOrigin = false;
        }
        if (sameOrigin) {
          frames.push({ frameId: fid, parentFrameId: currentFrameId, url: src || "about:blank" });
        } else {
          frames.push({ frameId: fid, parentFrameId: currentFrameId, omitted: "cross_origin" });
        }
      }

      var role = computeRole(current);
      var fInfo = fieldInfo(current, style);
      var ownText = fInfo ? "" : directText(current);
      var isInteractive =
        fInfo !== null ||
        role === "button" ||
        role === "link" ||
        role === "heading" ||
        role === "img" ||
        role === "checkbox" ||
        role === "radio" ||
        role === "tab" ||
        role === "menuitem" ||
        role === "dialog" ||
        current.hasAttribute("onclick") ||
        current.tabIndex >= 0;

      if (!isInteractive && !ownText) {
        current = walker.nextNode();
        continue;
      }

      if (!query && elements.length >= maxElements) {
        omittedCap += 1;
        current = walker.nextNode();
        continue;
      }

      var backendNodeId = getOrAssignId(current);
      parentIds.set(current, backendNodeId);

      var parentBackendNodeId = null;
      var ancestor = current.parentElement;
      while (ancestor) {
        var ancId = parentIds.get(ancestor);
        if (ancId !== undefined) {
          parentBackendNodeId = ancId;
          break;
        }
        ancestor = ancestor.parentElement;
      }

      var rect = current.getBoundingClientRect();
      var bounds = {
        x: Math.round(rect.left + offsetX),
        y: Math.round(rect.top + offsetY),
        width: Math.round(rect.width),
        height: Math.round(rect.height)
      };
      var states = computeStates(current, rect, style);

      var entry = {
        frameId: currentFrameId,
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
          name = (current.textContent || "").replace(/\\s+/g, " ").trim();
        }
        if (name) entry.name = name;
        if (ownText && ownText !== name) entry.text = ownText;
        if (tag === "A" && current.href) entry.href = current.href;
      }

      if (!matchesQuery(entry)) {
        current = walker.nextNode();
        continue;
      }
      if (elements.length >= maxElements) {
        omittedCap += 1;
        current = walker.nextNode();
        continue;
      }
      elements.push(entry);
      current = walker.nextNode();
    }
  }

  return {
    url: location.href,
    title: document.title || "",
    contentType: isPdf ? "application/pdf" : undefined,
    frames: frames,
    elements: elements,
    omittedCap: omittedCap
  };
})`;

export const DOM_QUERY_SELECTOR_SCRIPT = `(function(selector) {
${REGISTRY_PRELUDE}
  var found = null;
  try {
    found = document.querySelector(selector);
  } catch (e) {
    return null;
  }
  if (!found || !found.isConnected) return null;
  return getOrAssignId(found);
})`;

export const DOM_CENTER_BY_ID_SCRIPT = `(function(backendNodeId) {
${REGISTRY_PRELUDE}
  var el = lookupId(backendNodeId);
  if (!el) return null;
  var preRect = el.getBoundingClientRect();
  if (preRect.width === 0 && preRect.height === 0) return null;
  if (typeof el.scrollIntoView === "function") {
    el.scrollIntoView({ block: "center", inline: "center" });
  }
  var rect = el.getBoundingClientRect();
  if (rect.width === 0 && rect.height === 0) return { hiddenAfterScroll: true };
  return { x: Math.round(rect.left + rect.width / 2), y: Math.round(rect.top + rect.height / 2) };
})`;

export const DOM_CENTER_BY_SELECTOR_SCRIPT = `(function(selector) {
  var el = null;
  try {
    el = document.querySelector(selector);
  } catch (e) {
    return null;
  }
  if (!el || !el.isConnected) return null;
  var preRect = el.getBoundingClientRect();
  if (preRect.width === 0 && preRect.height === 0) return null;
  if (typeof el.scrollIntoView === "function") {
    el.scrollIntoView({ block: "center", inline: "center" });
  }
  var rect = el.getBoundingClientRect();
  if (rect.width === 0 && rect.height === 0) return { hiddenAfterScroll: true };
  return { x: Math.round(rect.left + rect.width / 2), y: Math.round(rect.top + rect.height / 2) };
})`;

export const DOM_FOCUS_EDITABLE_BY_ID_SCRIPT = `(function(backendNodeId) {
${REGISTRY_PRELUDE}
  var el = lookupId(backendNodeId);
  if (!el) return "not_found";
  var tag = el.tagName ? el.tagName.toUpperCase() : "";
  var editable = tag === "INPUT" || tag === "TEXTAREA" || el.isContentEditable === true;
  if (!editable) return "not_editable";
  if (typeof el.scrollIntoView === "function") el.scrollIntoView({ block: "center", inline: "center" });
  if (typeof el.focus === "function") el.focus();
  if (typeof el.select === "function") {
    try { el.select(); } catch (e) {}
  } else if (el.isContentEditable) {
    var range = document.createRange();
    range.selectNodeContents(el);
    var sel = window.getSelection();
    if (sel) {
      sel.removeAllRanges();
      sel.addRange(range);
    }
  }
  return "ok";
})`;

export const DOM_SELECT_OPTION_BY_ID_SCRIPT = `(function(args) {
${REGISTRY_PRELUDE}
  var el = lookupId(args.backendNodeId);
  if (!el) return "not_found";
  if (!el.tagName || el.tagName.toUpperCase() !== "SELECT") return "field_mismatch";
  var options = Array.from(el.options || []);
  var match = options.find(function(opt) {
    if (args.value !== null && opt.value === args.value) return true;
    if (args.label !== null) {
      var label = (opt.label || opt.textContent || "").trim();
      if (label === args.label) return true;
    }
    return false;
  });
  if (!match) return "not_found";
  match.selected = true;
  el.value = match.value;
  el.dispatchEvent(new Event("input", { bubbles: true }));
  el.dispatchEvent(new Event("change", { bubbles: true }));
  return "ok";
})`;

export const DOM_SELECT_TEXT_BY_ID_SCRIPT = `(function(args) {
${REGISTRY_PRELUDE}
  var el = lookupId(args.backendNodeId);
  if (!el || !args.text) return "not_found";
  var needle = args.text;
  var occurrence = args.occurrence;
  var prefix = args.prefix;
  var suffix = args.suffix;
  var mode = args.selection;

  function findMatch(haystack) {
    var count = 0;
    var from = 0;
    while (from <= haystack.length) {
      var idx = haystack.indexOf(needle, from);
      if (idx === -1) return null;
      var prefixOk = !prefix || (idx >= prefix.length && haystack.slice(idx - prefix.length, idx) === prefix);
      var end = idx + needle.length;
      var suffixOk = !suffix || haystack.slice(end, end + suffix.length) === suffix;
      if (prefixOk && suffixOk) {
        if (count === occurrence) return { start: idx, end: end };
        count += 1;
      }
      from = idx + 1;
    }
    return null;
  }

  if (typeof el.setSelectionRange === "function" && typeof el.value === "string") {
    var found = findMatch(el.value);
    if (!found) return "not_found";
    if (typeof el.focus === "function") el.focus();
    var start = mode === "cursor_after" ? found.end : found.start;
    var end = mode === "cursor_before" ? found.start : found.end;
    el.setSelectionRange(start, end);
    return "ok";
  }

  var walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
  var segments = [];
  var full = "";
  var current = walker.nextNode();
  while (current) {
    var val = current.nodeValue || "";
    segments.push({ node: current, start: full.length, end: full.length + val.length });
    full += val;
    current = walker.nextNode();
  }
  var match = findMatch(full);
  if (!match) return "not_found";
  function locate(offset) {
    for (var i = 0; i < segments.length; i += 1) {
      var seg = segments[i];
      if (offset >= seg.start && offset <= seg.end) {
        return { node: seg.node, offset: offset - seg.start };
      }
    }
    var last = segments[segments.length - 1];
    return last ? { node: last.node, offset: last.end - last.start } : null;
  }
  var startPos = locate(mode === "cursor_after" ? match.end : match.start);
  var endPos = locate(mode === "cursor_before" ? match.start : match.end);
  if (!startPos || !endPos) return "not_found";
  var range = document.createRange();
  range.setStart(startPos.node, startPos.offset);
  range.setEnd(endPos.node, endPos.offset);
  var sel = window.getSelection();
  if (!sel) return "not_found";
  sel.removeAllRanges();
  sel.addRange(range);
  return "ok";
})`;

export const DOM_CHECK_FILE_INPUT_BY_ID_SCRIPT = `(function(args) {
${REGISTRY_PRELUDE}
  var el = lookupId(args.backendNodeId);
  if (!el) return "field_mismatch";
  if (!el.tagName || el.tagName.toUpperCase() !== "INPUT") return "field_mismatch";
  if ((el.getAttribute("type") || "").toLowerCase() !== "file") return "field_mismatch";
  if (el.disabled === true) return "field_mismatch";
  if (args.fileCount > 1 && !el.multiple) return "params_not_allowed";
  return "ok";
})`;

export const DOM_GET_ELEMENT_BY_ID_SCRIPT = `(function(backendNodeId) {
${REGISTRY_PRELUDE}
  return lookupId(backendNodeId);
})`;
