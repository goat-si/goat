  // A page can name a form's field parentNode, and the form answers with that: a walk up the page would never end. So
  // what any element is asked for comes from the prototype.
  function native(proto, key) {
    var get = Object.getOwnPropertyDescriptor(proto, key).get;
    return function (node) { return get.call(node); };
  }
  var parentNodeOf = native(Node.prototype, "parentNode");
  var parentElementOf = native(Node.prototype, "parentElement");
  var childNodesOf = native(Node.prototype, "childNodes");
  var shadowRootOf = native(Element.prototype, "shadowRoot");
  var slotOfElement = native(Element.prototype, "assignedSlot");
  var slotOfText = native(Text.prototype, "assignedSlot");
  function assignedSlotOf(node) {
    var type = nodeTypeOf(node);
    return type === 1 ? slotOfElement(node) : type === 3 ? slotOfText(node) : null;
  }
  function flatParent(node) {
    return assignedSlotOf(node) || parentNodeOf(node) || node.host || null;
  }
  var firstChildOf = native(Node.prototype, "firstChild");
  var nextSiblingOf = native(Node.prototype, "nextSibling");
  var nodeTypeOf = native(Node.prototype, "nodeType");
  var tagNameOf = native(Element.prototype, "tagName");
  function tagOf(el) {
    return tagNameOf(el).toUpperCase();
  }
  function method(proto, key) {
    return Function.prototype.call.bind(proto[key]);
  }
  var attributeOf = method(Element.prototype, "getAttribute");
  var hasAttribute = method(Element.prototype, "hasAttribute");
  var closestOf = method(Element.prototype, "closest");
  var matches = method(Element.prototype, "matches");
  var boxOf = method(Element.prototype, "getBoundingClientRect");
  var rootNodeOf = method(Node.prototype, "getRootNode");
  // The root of an element that left the page can be an element.
  function queryIn(root, selector) {
    var type = nodeTypeOf(root);
    var proto = type === 9 ? Document.prototype : type === 1 ? Element.prototype : DocumentFragment.prototype;
    return proto.querySelector.call(root, selector);
  }
  function byId(root, id) {
    return id ? queryIn(root, "#" + CSS.escape(id)) : null;
  }
  // How far a page is scrolled, and how far it can be.
  function scrolledTo(page) {
    if (!page) return undefined;
    return { x: page.scrollLeft, y: page.scrollTop, maxX: page.scrollWidth - page.clientWidth, maxY: page.scrollHeight - page.clientHeight };
  }
  // Shared scope of observe.js, joined in direct_cdp/scripts.rs.
  var SENSITIVE_AUTOCOMPLETE = /\b(?:current-password|new-password|one-time-code|cc-number|cc-csc|cc-exp|cc-exp-month|cc-exp-year|cc-name)\b/i;
  var SENSITIVE_HINT = /(?:passw(?:or)?d|passwd|secret|otp|totp|2fa|mfa|verification[-_ ]?code|pin[-_ ]?code|cvv|cvc|card[-_ ]?num|credit[-_ ]?card|ssn|social[-_ ]?security|api[-_ ]?key|access[-_ ]?token|private[-_ ]?key|비밀\s*번호|패스워드|암호|인증\s*번호|보안\s*문자|보안\s*코드|주민\s*(?:등록\s*)?번호|카드\s*번호|유효\s*기간|간편\s*비밀\s*번호|결제\s*비밀\s*번호|계좌\s*번호|생년\s*월일|passcode|passphrase|\bpass\b|token|one[-_ ]?time[-_ ]?(?:pass)?code|security[-_ ]?code|csc|보안\s*카드|패스\s*코드|비번|密码|验证码|身份证|银行卡|パスワード|暗証番号|パスコード)/i;
  var NON_SENSITIVE_INPUT_TYPES = { checkbox: true, radio: true, button: true, submit: true, reset: true, image: true, range: true, color: true, file: true };
  var INPUT_KINDS = ["text", "password", "email", "number", "tel", "url", "search", "date", "checkbox", "radio", "range", "file"];
  var CARD_CANDIDATE_RE = /(?:^|[^0-9-])([0-9]{4}(?:[ -][0-9]{4}){3}|[0-9]{4}[ -][0-9]{6}[ -][0-9]{4,5}|[0-9]{13,19})(?![0-9]|-[0-9])/g;
  var CARD_ISSUER_RE = /^(?:4|5[1-5]|2[2-7]|3[47]|3[0689]|6[0-9]|9)/;
  var tracker = globalThis.__goat2_sensitive_tracker__ || null;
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

  function isTracked(el) {
    try {
      var watcher = globalThis.__goat2_filled_input_watcher__ || null;
      if (watcher && typeof watcher.isFilledSecret === "function" && watcher.isFilledSecret(el)) return true;
    } catch (_) {}
    if (!tracker || typeof tracker.isTrackedSensitive !== "function") return false;
    try { return Boolean(tracker.isTrackedSensitive(el)); } catch (_) { return false; }
  }
  function fieldKind(tag, type, tracked) {
    if (tracked) return "password";
    if (tag === "TEXTAREA") return "textarea";
    if (tag === "SELECT") return "select";
    if (tag !== "INPUT") return "contenteditable";
    return INPUT_KINDS.indexOf(type) >= 0 ? type : "other";
  }
  function optionLabel(option) {
    // An option can hold elements, and some of them can be hidden, dots or in a slot. The marks say so to the host.
    for (var child = attributeOf(option, "label") ? null : firstChildOf(option); child; child = nextSiblingOf(child)) {
      if (nodeTypeOf(child) === 1) return visibleText(option);
    }
    return drawnWords(option.label || option.textContent || "", option).trim();
  }
  var MAX_OPTIONS = 50;
  // An option as it is listed, by its place in el.options, which selecting by index counts in too, or null when hidden.
  function listedOption(option, index) {
    var group = parentElementOf(option);
    var grouped = Boolean(group) && tagOf(group) === "OPTGROUP";
    function shows(part) {
      return isDisplayed(part, frame.win.getComputedStyle(part));
    }
    if (!shows(option) || (grouped && !shows(group))) return null;
    var listed = { index: index, label: optionLabel(option) };
    if (option.disabled || (grouped && group.disabled)) listed.disabled = true;
    return listed;
  }
  // The first options a person can see. A chosen one further on takes the last place. The rest is only counted.
  function listOptions(el, state) {
    if (reading || tagOf(el) !== "SELECT") return;
    var options = el.options;
    var listed = [];
    var at = 0;
    for (; at < options.length && at < 1000 && listed.length < MAX_OPTIONS; at += 1) {
      var option = listedOption(options[at], at);
      if (option) listed.push(option);
    }
    var more = options.length - at;
    var chosen = el.selectedIndex >= at ? listedOption(options[el.selectedIndex], el.selectedIndex) : null;
    if (chosen) {
      if (listed.length === MAX_OPTIONS) listed.pop();
      else more -= 1;
      listed.push(chosen);
    }
    state.options = listed;
    if (more > 0) state.moreOptions = more;
  }
  // What is chosen in a control that takes no typed text, or null.
  function chosenState(el, tag, type) {
    if (tag === "SELECT") {
      var labels = Array.from(el.selectedOptions || [], optionLabel).filter(Boolean);
      return { filled: labels.length > 0, selected: labels };
    }
    if (tag !== "INPUT") return null;
    if (type === "checkbox" || type === "radio") return { filled: Boolean(el.checked), checked: Boolean(el.checked) };
    return type === "file" ? { filled: Boolean(el.files && el.files.length > 0) } : null;
  }
  function holdsSecret(el, style, type, value) {
    if (type === "password" || (style && isDotted(style))) return true;
    var autocomplete = tracker && typeof tracker.readAttr === "function" ? tracker.readAttr(el, "autocomplete") : attributeOf(el, "autocomplete");
    if (SENSITIVE_AUTOCOMPLETE.test(autocomplete || "")) return true;
    var hints = ["name", "id", "aria-label", "placeholder", "title"].map(function (key) { return attributeOf(el, key) || ""; });
    return hints.concat(allLabelTextsForInput(el, rawText)).some(function (hint) { return SENSITIVE_HINT.test(hint); }) ||
      containsLuhnCardNumber(value);
  }
  function fieldInfo(el, style) {
    var tag = tagOf(el);
    var native = tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT";
    var editable = el.isContentEditable === true || attributeOf(el, "role") === "textbox";
    if (!native && !editable) return null;
    var type = tag === "INPUT" ? (attributeOf(el, "type") || "text").toLowerCase() : "";
    var tracked = isTracked(el);
    if (!tracked && (type === "hidden" || type === "button" || type === "submit" || type === "reset")) return null;
    var value = native && tag !== "SELECT" ? safeReadFieldValue(el, tag) : editable ? el.textContent || "" : "";
    var sensitive = tracked || (!NON_SENSITIVE_INPUT_TYPES[type] && holdsSecret(el, style, type, value));
    // Plain text drawn as a field is page text, unless what it is labelled with makes it a secret.
    if (!native && el.isContentEditable !== true && !sensitive) return null;
    var chosen = (tracked ? null : chosenState(el, tag, type)) || { filled: (native ? value : value.trim()).length > 0 };
    var state = { kind: fieldKind(tag, type, tracked), filled: chosen.filled };
    if (el.required === true || attributeOf(el, "aria-required") === "true") state.required = true;
    if (chosen.checked !== undefined) state.checked = chosen.checked;
    if (chosen.selected !== undefined) state.selected = chosen.selected;
    var isNumber = state.kind === "number" || state.kind === "range";
    if (!sensitive && isNumber && value.length > 0 && !containsLuhnCardNumber(value)) state.value = value;
    return { field: state, sensitive: sensitive };
  }

  function computeStates(el, rect, style) {
    var states = [];
    if (matches(el, ":disabled") || attributeOf(el, "aria-disabled") === "true") states.push("disabled");
    if (el.checked === true || attributeOf(el, "aria-checked") === "true") states.push("checked");
    if (attributeOf(el, "aria-checked") === "mixed" || attributeOf(el, "aria-pressed") === "mixed") states.push("mixed");
    var exp = attributeOf(el, "aria-expanded");
    if (exp === "true") states.push("expanded");
    else if (exp === "false") states.push("collapsed");
    else {
      var tag = tagOf(el);
      var parent = tag === "SUMMARY" ? parentElementOf(el) : null;
      var details = tag === "DETAILS" ? el : parent && tagOf(parent) === "DETAILS" ? parent : null;
      if (details) states.push(details.open === true ? "expanded" : "collapsed");
    }
    if (attributeOf(el, "aria-pressed") === "true") states.push("pressed");
    if (attributeOf(el, "aria-selected") === "true") states.push("selected");
    if (el.readOnly === true || hasAttribute(el, "readonly") || attributeOf(el, "aria-readonly") === "true") states.push("readonly");
    if (el.required === true || hasAttribute(el, "required") || attributeOf(el, "aria-required") === "true") states.push("required");
    var inv = attributeOf(el, "aria-invalid");
    if (inv && inv !== "false") states.push("invalid");
    if (attributeOf(el, "aria-modal") === "true") states.push("modal");
    var cur = attributeOf(el, "aria-current");
    if (cur && cur !== "false") states.push("active");
    var rootNode = rootNodeOf(el);
    if (frame.doc.activeElement === el || (rootNode && rootNode.activeElement === el)) states.push("focused");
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
