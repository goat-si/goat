(function(args, node) {
  // Three calls replace the text of a field: "looks" judges it before the click, "marks" selects all it holds once the
  // click has focused it, "took" says what became of the text the host then inserted. Each is a call of its own, so a
  // dialog the page opens stops the ones after it. The scope around this script brings the field helpers and isSecretField.
  // node is the element itself when the host resolved it (a closed shadow root's element has no walker id).
  // "ends" is a call on its own: it puts the caret behind all that the focused field holds, for text that is typed on.
  // args.set is a set_value: it writes a secret field too, and sends an editor its lines one by one. "going" says whether
  // the first input replaced the text and left the focus, so that no line goes into old text or presses a button.
  var PIN_KEY = "__goat2_replace_pin__";
  // An editor with one of these inside would lose it without a word.
  var FIELDS = "input,textarea,select,iframe,object,embed,[contenteditable='']," +
    "[contenteditable=true],[contenteditable=plaintext-only]";
  var pin = globalThis[PIN_KEY];
  if (pin && pin.key !== args.key) pin = null;

  // Why the field takes no replacement, or null. A field may be read-only until it has the focus.
  function refusal(el, focused) {
    if (!args.set && isSecretField(el)) return "redaction_refused";
    if (el.closest(CODE_EDITORS)) return "field_mismatch";
    if (isNative(el)) {
      var takes = takesText(el) || (args.set && isPassword(el) && !el.matches(":disabled"));
      return !takes || (focused && el.readOnly) ? "field_mismatch" : null;
    }
    return el.isContentEditable && !el.querySelector(FIELDS) ? null : "field_mismatch";
  }
  function isPassword(el) { return el.tagName === "INPUT" && el.type === "password"; }
  // A wrapper, or a component with an open shadow root, stands for the one field in it, which a click on it focuses.
  function fieldIn(target) {
    if (!target || isNative(target) || target.isContentEditable) return target;
    var inside = (target.shadowRoot || target).querySelectorAll("input:not([type=hidden]),textarea,[contenteditable]:not([contenteditable=false])");
    return inside.length === 1 ? inside[0] : target;
  }
  // The element with the focus where the target is. A click on a wrapper puts it into a field inside.
  function focusedAt(target) {
    var at = target.getRootNode().activeElement;
    for (var depth = 0; at && depth < 32; depth += 1) {
      var inner = null;
      try { inner = (at.shadowRoot || at.contentDocument || {}).activeElement; } catch (_) {}
      if (!inner) break;
      at = inner;
    }
    return at;
  }
  function caretToEnd(el) {
    try {
      if (isNative(el)) { el.setSelectionRange(el.value.length, el.value.length); return; }
    } catch (_) {
      // Email and number fields take no position, but the caret in them moves like any other.
    }
    el.ownerDocument.defaultView.getSelection().modify("move", "forward", "documentboundary");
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
  function selectedText(el) { return el.ownerDocument.defaultView.getSelection().toString(); }
  function letGo() {
    var last = globalThis[PIN_KEY];
    delete globalThis[PIN_KEY];
    if (last && last.letGo) last.letGo();
  }
  // Email and number fields do not tell their selection. An editor can hold a hint that no selection takes in, so its
  // selection is compared with what selecting all of it gave.
  function isAllSelected(el) {
    if (isNative(el)) return el.selectionStart === null || (el.selectionStart === 0 && el.selectionEnd === el.value.length);
    return selectedText(el) === pin.all;
  }
  function lines(text) { return String(text).normalize("NFC").replace(/\r\n?/g, "\n"); }
  // An editor shows the gap between two paragraphs as empty lines, and keeps some spaces as no-break ones.
  function holds(el, text) {
    return isNative(el) ? lines(el.value) === lines(text) : textOf(el).replace(/\n+/g, "\n") === plain(text).replace(/\n+/g, "\n");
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

  if (args.phase === "ends") {
    letGo();
    var named = targetField(args, node);
    var typed = named && focusedAt(named);
    if (!typed) return "gone";
    // A code editor, and what holds no text, keeps its own caret.
    if (typed.closest(CODE_EDITORS) || !(isNative(typed) ? takesText(typed) || isPassword(typed) : typed.isContentEditable)) return "ok";
    caretToEnd(typed);
    // A page may place the caret itself a moment after the click.
    return drawn().then(function() {
      if (isLive(typed) && focusedAt(named) === typed) caretToEnd(typed);
      return "ok";
    });
  }
  if (args.phase === "looks") {
    letGo();
    var field = targetField(args, node);
    if (args.set) field = fieldIn(field);
    if (!field) return "field_mismatch";
    var why = refusal(field, false);
    if (why === null) globalThis[PIN_KEY] = { key: args.key, field: field, before: null };
    return why || "ok";
  }
  if (!pin) return "gone";
  var el = pin.field;
  if (args.phase === "going") {
    if (!isLive(el)) return "gone";
    if (pin.stopped || (textOf(el) === pin.before && pin.before !== plain(args.first))) return "not_replaced";
    return holdsFocus(el) ? "ok" : "focus_mismatch";
  }

  if (args.phase === "marks") {
    var check = function() {
      if (!isLive(el)) return "gone";
      return holdsFocus(el) ? refusal(el, true) : "focus_mismatch";
    };
    var early = check();
    if (early) return early;
    selectAll(el);
    pin.all = isNative(el) ? null : selectedText(el);
    return drawn().then(function() {
      var late = check();
      if (late) return late;
      pin.before = textOf(el);
      if (!isAllSelected(el)) return "not_selected";
      var first = args.set && typeof args.first === "string" ? args.first : args.text;
      guardInsert(pin, el, plain(first), function() { return check() === null && isAllSelected(el); });
      return "ok";
    });
  }

  if (pin.before === null) return "gone";
  var before = plain(pin.before);
  var wanted = plain(args.text);
  var until = performance.now() + 500;
  return (async function() {
    while (isLive(el) && !pin.stopped && textOf(el) === before && before !== wanted && performance.now() < until) await wait(10);
    // A framework may put the old text back a moment later.
    await wait(50);
    if (globalThis[PIN_KEY] === pin) delete globalThis[PIN_KEY];
    if (pin.letGo) pin.letGo();
    if (pin.stopped) return "not_replaced";
    if (!isLive(el)) return "gone";
    var now = textOf(el);
    if (holds(el, args.text)) return "ok";
    // The page kept its text, or made the same of the new one again: for a set_value that is another value, and no mix.
    if (args.set && now === before) return "differs";
    return isUnreplaced(now, before, wanted) ? "not_replaced" : "differs";
  })();
})
