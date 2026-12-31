(function(args, node) {
  // Three calls paste text where the caret is: "looks" judges the field before the click, "paste" hands the page a paste
  // event with the text and says whether the host has to insert it, "took" says whether the field changed. The system
  // clipboard is never read or written. The scope around this script brings the field helpers and isSecretField.
  var PIN_KEY = "__goat2_paste_pin__";
  var pin = globalThis[PIN_KEY];
  if (pin && pin.key !== args.key) pin = null;

  // An editor draws its text beside the element that has the keyboard.
  function scopeOf(el) { return (typeof el.closest === "function" && el.closest(CODE_EDITORS)) || el; }
  function refusal(el) {
    if (isSecretField(el)) return "redaction_refused";
    if (isNative(el)) return takesText(el) && !el.readOnly ? null : "field_mismatch";
    return el.isContentEditable || scopeOf(el) !== el || el.matches(CODE_EDITORS) ? null : "field_mismatch";
  }
  // The element that has the keyboard, through open shadow roots and frames of the same site.
  function focusedIn(doc) {
    var at = doc.activeElement;
    for (var depth = 0; at && depth < 32; depth += 1) {
      var inner = null;
      try { inner = at.shadowRoot ? at.shadowRoot.activeElement : at.contentDocument ? at.contentDocument.activeElement : null; } catch (_) {}
      if (!inner) break;
      at = inner;
    }
    return at;
  }
  function heldBy(field) {
    var active = field.getRootNode().activeElement;
    var scope = scopeOf(field);
    return active && (active === field || scope.contains(active)) ? active : null;
  }
  // The text of HTML with its lines kept, for a field that takes no HTML.
  function plainOf(html) {
    var page = new DOMParser().parseFromString(html, "text/html");
    page.querySelectorAll("style,script,template").forEach(function(one) { one.remove(); });
    page.querySelectorAll("br").forEach(function(one) { one.replaceWith("\n"); });
    page.querySelectorAll("p,div,li,tr,h1,h2,h3,h4,h5,h6,blockquote,pre,section,article").forEach(function(one) {
      one.before("\n");
      one.after("\n");
    });
    return page.body.textContent.replace(/\n{2,}/g, "\n").replace(/^\n|\n$/g, "");
  }
  function squash(text) { return plain(text).replace(/\s+/g, " ").trim().toLowerCase(); }
  function countOf(text, wanted) { return wanted === "" ? 0 : squash(text).split(wanted).length - 1; }

  if (args.phase === "looks") {
    var last = globalThis[PIN_KEY];
    delete globalThis[PIN_KEY];
    if (last && last.letGo) last.letGo();
    var field = args.focused ? focusedIn(document) : targetField(args, node);
    if (!isLive(field)) return "field_mismatch";
    var why = refusal(field);
    if (why === null || (why === "field_mismatch" && field.readOnly && takesText(field) && !args.focused)) {
      globalThis[PIN_KEY] = { key: args.key, field: field, before: null };
      return "ok";
    }
    return why;
  }
  if (!pin) return "gone";
  var scope = scopeOf(pin.field);

  if (args.phase === "paste") {
    if (pin.before !== null) return "gone";
    var check = function() {
      if (!isLive(pin.field)) return "gone";
      var at = heldBy(pin.field);
      return at ? refusal(at) : "focus_mismatch";
    };
    var early = check();
    if (early) return early;
    var text = args.html ? plainOf(args.text) : args.text;
    var data = new DataTransfer();
    data.setData("text/plain", text);
    if (args.html) data.setData("text/html", args.text);
    pin.before = textOf(scope);
    pin.wanted = squash(text);
    var event = new ClipboardEvent("paste", { bubbles: true, cancelable: true, composed: true, clipboardData: data });
    var open = heldBy(pin.field).dispatchEvent(event);
    if (!open) return "handled";
    return drawn().then(function() {
      // A page that put the text in without cancelling the event gets it once. Any other change leaves it to the insert, as
      // in a browser.
      if (!isLive(scope) || countOf(textOf(scope), pin.wanted) > countOf(pin.before, pin.wanted)) return "handled";
      if (text === "") return "not_pasted";
      pin.before = textOf(scope);
      var late = check();
      if (late) return late === "focus_mismatch" ? "gone" : late;
      guardInsert(pin, pin.field, plain(text), function() { return check() === null; });
      return "insert\n" + text;
    });
  }

  if (pin.before === null) return "gone";
  return (async function() {
    var until = performance.now() + 500;
    while (isLive(scope) && textOf(scope) === pin.before && performance.now() < until) await wait(10);
    await wait(50);
    if (globalThis[PIN_KEY] === pin) delete globalThis[PIN_KEY];
    if (pin.letGo) pin.letGo();
    if (!isLive(scope)) return "gone";
    var now = textOf(scope);
    if (now === pin.before) return "not_pasted";
    return pin.wanted === "" || countOf(now, pin.wanted) > 0 ? "ok" : "differs";
  })();
})
