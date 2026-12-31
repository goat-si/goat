(function(args) {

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
    // A removed same-origin frame keeps its elements connected to a document nobody sees.
    if (!el || !el.isConnected || (el.ownerDocument && !el.ownerDocument.defaultView)) {
      reg.idToEl.delete(id);
      if (el) reg.elToId.delete(el);
      return null;
    }
    return el;
  }

  var el = lookupId(args.backendNodeId);
  if (!el) return "not_found";
  // The same rules as sensitive_values.js: such a field never says whether a guess is right.
  var SENSITIVE_AC = /(?:current-password|new-password|one-time-code|cc-)/i;
  var SENSITIVE_HINT = /(?:passw(?:or)?d|passwd|passcode|secret|token|otp|totp|2fa|mfa|verification[-_ ]?code|security[-_ ]?code|pin[-_ ]?code|cvv|cvc|csc|card[-_ ]?num|credit[-_ ]?card|ssn|social[-_ ]?security|api[-_ ]?key|private[-_ ]?key|비밀\s*번호|패스워드|암호|인증\s*번호|보안\s*문자|보안\s*코드|주민\s*(?:등록\s*)?번호|카드\s*번호|유효\s*기간|계좌\s*번호|생년\s*월일|passphrase|\bpass\b|one[-_ ]?time[-_ ]?(?:pass)?code|보안\s*카드|패스\s*코드|비번|密码|验证码|身份证|银行卡|パスワード|暗証番号|パスコード)/i;
  var PLAIN_TYPES = { checkbox: true, radio: true, button: true, submit: true, reset: true, image: true, range: true, color: true, file: true };
  function attr(node, name) { return (typeof node.getAttribute === "function" && node.getAttribute(name)) || ""; }
  function masked(node) {
    for (var cur = node; cur && cur.nodeType === 1; cur = cur.parentElement) {
      if (dotted(cur)) return true;
    }
    return false;
  }
  // Whether the page draws this as dots. Text looks as the element or the slot around it does.
  function dotted(node, part) {
    var sec = String(getComputedStyle(node, part || null).getPropertyValue("-webkit-text-security") || "").trim().toLowerCase();
    return sec !== "" && sec !== "none";
  }
  // Whether some text in node is dots, which a right guess must not find out.
  function holdsDots(node) {
    var texts = node.ownerDocument.createTreeWalker(node, NodeFilter.SHOW_TEXT);
    for (var text = node.nodeType === 3 ? node : texts.nextNode(); text; text = texts.nextNode()) {
      var around = text.assignedSlot || text.parentElement || (text.parentNode && text.parentNode.host);
      if (around && (text.nodeValue || "").trim() && dotted(around, around.tagName === "DETAILS" ? "::details-content" : null)) return true;
    }
    return false;
  }
  function hints(node) {
    var out = [attr(node, "name"), attr(node, "id"), attr(node, "aria-label"), attr(node, "placeholder"), attr(node, "title")];
    var ids = attr(node, "aria-labelledby").split(/\s+/);
    for (var i = 0; i < ids.length; i += 1) {
      var ref = ids[i] ? node.ownerDocument.getElementById(ids[i]) : null;
      if (ref) out.push(ref.textContent || "");
    }
    for (var j = 0; node.labels && j < node.labels.length; j += 1) out.push(node.labels[j].textContent || "");
    return out.join(" ");
  }
  var tag = (el.tagName || "").toUpperCase();
  var type = tag === "INPUT" ? String(el.type || "text").toLowerCase() : "";
  var editable = tag === "INPUT" || tag === "TEXTAREA" || el.isContentEditable === true || attr(el, "role") === "textbox";
  if (type === "password" || masked(el)) return "sensitive";
  if (editable && !PLAIN_TYPES[type] && (SENSITIVE_AC.test(attr(el, "autocomplete")) || SENSITIVE_HINT.test(hints(el)))) return "sensitive";
  if (tag === "SELECT") {
    for (var k = 0; k < el.options.length; k += 1) {
      var option = el.options[k];
      if (option.selected && (option.value === args.value || (option.label || option.textContent || "").trim() === args.value)) return dotted(option) || holdsDots(option) ? "differs" : "match";
    }
    return "differs";
  }
  var current = typeof el.value === "string" ? el.value : (el.textContent || "").trim();
  return current === args.value && !holdsDots(el) ? "match" : "differs";
})
