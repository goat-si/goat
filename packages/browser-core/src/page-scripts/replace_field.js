(function(args, node) {
  // Three calls replace the text of a field: "looks" judges it before the click, "marks" selects all it holds once the
  // click has focused it, "took" says what became of the text the host then inserted. Each is a call of its own, so a
  // dialog the page opens stops the ones after it. The scope around this script brings the field helpers and isSecretField.
  // node is the element itself when the host resolved it (a closed shadow root's element has no walker id).
  var PIN_KEY = "__goat2_replace_pin__";
  // An editor with one of these inside would lose it without a word.
  var FIELDS = "input,textarea,select,iframe,object,embed,[contenteditable='']," +
    "[contenteditable=true],[contenteditable=plaintext-only]";
  var pin = globalThis[PIN_KEY];
  if (pin && pin.key !== args.key) pin = null;

  // Why the field takes no replacement, or null. A field may be read-only until it has the focus.
  function refusal(el, focused) {
    if (isSecretField(el)) return "redaction_refused";
    if (el.closest(CODE_EDITORS)) return "field_mismatch";
    if (isNative(el)) {
      return !takesText(el) || (focused && el.readOnly) ? "field_mismatch" : null;
    }
    return el.isContentEditable && !el.querySelector(FIELDS) ? null : "field_mismatch";
  }
  function holdsFocus(el) {
    var active = el.getRootNode().activeElement;
    return active === el || (!isNative(el) && el.contains(active));
  }
  function selectAll(el) {
    if (isNative(el)) { el.select(); return; }
    var range = el.ownerDocument.createRange();
    range.selectNodeContents(el);
    var selection = el.ownerDocument.defaultView.getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
  }
  // Email and number fields do not tell their selection.
  function isAllSelected(el) {
    if (isNative(el)) return el.selectionStart === null || (el.selectionStart === 0 && el.selectionEnd === el.value.length);
    if (textOf(el) === "") return true;
    return plain(el.ownerDocument.defaultView.getSelection().toString()).trim() === textOf(el).trim();
  }
  // The page kept its old text, dropped the new one, or holds both.
  function isUnreplaced(now, before, wanted) {
    if (now === before || now === "") return true;
    if (before === "" || wanted === "") return false;
    // A field may change the case of what it takes.
    now = now.toLowerCase();
    before = before.toLowerCase();
    wanted = wanted.toLowerCase();
    var at = now.indexOf(wanted);
    if (at !== -1 && now.slice(0, at) + now.slice(at + wanted.length) === before) return true;
    return now.length > before.length && now.startsWith(before) && wanted.startsWith(now.slice(before.length));
  }

  if (args.phase === "looks") {
    var last = globalThis[PIN_KEY];
    delete globalThis[PIN_KEY];
    if (last && last.letGo) last.letGo();
    var field = targetField(args, node);
    if (!field) return "field_mismatch";
    var why = refusal(field, false);
    if (why === null) globalThis[PIN_KEY] = { key: args.key, field: field, before: null };
    return why || "ok";
  }
  if (!pin) return "gone";
  var el = pin.field;

  if (args.phase === "marks") {
    var check = function() {
      if (!isLive(el)) return "gone";
      return holdsFocus(el) ? refusal(el, true) : "focus_mismatch";
    };
    var early = check();
    if (early) return early;
    selectAll(el);
    return drawn().then(function() {
      var late = check();
      if (late) return late;
      pin.before = textOf(el);
      if (!isAllSelected(el)) return "not_selected";
      guardInsert(pin, el, plain(args.text), function() { return check() === null && isAllSelected(el); });
      return "ok";
    });
  }

  if (pin.before === null) return "gone";
  var wanted = plain(args.text);
  var until = performance.now() + 500;
  return (async function() {
    while (isLive(el) && textOf(el) === pin.before && pin.before !== wanted && performance.now() < until) await wait(10);
    // A framework may put the old text back a moment later.
    await wait(50);
    if (globalThis[PIN_KEY] === pin) delete globalThis[PIN_KEY];
    if (pin.letGo) pin.letGo();
    if (!isLive(el)) return "gone";
    var now = textOf(el);
    if (now === wanted) return "ok";
    return isUnreplaced(now, pin.before, wanted) ? "not_replaced" : "differs";
  })();
})
