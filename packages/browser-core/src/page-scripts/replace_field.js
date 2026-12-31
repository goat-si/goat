(function(args, node) {
  // Three calls replace the text of a field: "looks" judges it before the click, "marks" selects all it holds once the
  // click has focused it, "took" says what became of the text the host then inserted. Each is a call of its own, so a
  // dialog the page opens stops the ones after it. isSecretField comes from the scope around this script.
  // node is the element itself when the host resolved it (a closed shadow root's element has no walker id).
  var PIN_KEY = "__goat2_replace_pin__";
  var TEXT_TYPES = ["text", "search", "email", "url", "tel", "number"];
  var CODE_EDITORS = ".monaco-editor,.cm-editor,.ace_editor,.CodeMirror";
  // An editor with one of these inside would lose it without a word.
  var FIELDS = "input,textarea,select,iframe,object,embed,[contenteditable='']," +
    "[contenteditable=true],[contenteditable=plaintext-only]";
  var pin = globalThis[PIN_KEY];
  if (pin && pin.key !== args.key) pin = null;

  function lookupId(id) {
    var reg = globalThis.__goat2_isolated_reg__;
    var ref = reg && reg.idToEl instanceof Map ? reg.idToEl.get(id) : null;
    return ref && typeof WeakRef === "function" && ref instanceof WeakRef ? ref.deref() : ref;
  }
  function isLive(el) { return Boolean(el && el.isConnected && el.ownerDocument.defaultView); }
  function isNative(el) { return el.tagName === "INPUT" || el.tagName === "TEXTAREA"; }
  // The field a click on the element types into: itself, the control of its label, or the editor around it.
  function fieldOf(el) {
    var label = typeof el.closest === "function" ? el.closest("label") : null;
    var at = !isNative(el) && !el.isContentEditable && label && label.control ? label.control : el;
    while (at.isContentEditable && at.parentElement && at.parentElement.isContentEditable) at = at.parentElement;
    return at;
  }
  // Why the field takes no replacement, or null. A field may be read-only until it has the focus.
  function refusal(el, focused) {
    if (isSecretField(el)) return "redaction_refused";
    if (el.closest(CODE_EDITORS)) return "field_mismatch";
    if (isNative(el)) {
      var typed = el.tagName === "TEXTAREA" || TEXT_TYPES.indexOf(el.type) !== -1;
      return !typed || el.matches(":disabled") || (focused && el.readOnly) ? "field_mismatch" : null;
    }
    return el.isContentEditable && !el.querySelector(FIELDS) ? null : "field_mismatch";
  }
  function holdsFocus(el) {
    var active = el.getRootNode().activeElement;
    return active === el || (!isNative(el) && el.contains(active));
  }
  function plain(text) { return String(text).normalize("NFC").replace(/\r\n?/g, "\n").replace(/\u00a0/g, " "); }
  // An editor ends its last line with a break of its own.
  function textOf(el) { return isNative(el) ? plain(el.value) : plain(el.innerText).replace(/\n$/, ""); }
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
  function wait(ms) { return new Promise(function(resolve) { setTimeout(resolve, ms); }); }
  // Every window of the page that this one may read: the focus can move from a frame to its page and back.
  function windowsAround(win) {
    var all = [];
    function isOpen(at) { try { return Boolean(at.document); } catch (_) { return false; } }
    function add(at) {
      if (!isOpen(at)) return;
      all.push(at);
      for (var i = 0; i < at.length; i += 1) add(at[i]);
    }
    while (win.parent !== win && isOpen(win.parent)) win = win.parent;
    add(win);
    return all;
  }
  // A page that is not painted draws no frame.
  function drawn() {
    return Promise.race([new Promise(function(resolve) { requestAnimationFrame(resolve); }), wait(100)]);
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
    var target = node || lookupId(args.backendNodeId);
    if (target && target.nodeType === 3) target = target.parentElement;
    if (!isLive(target)) return "field_mismatch";
    var field = fieldOf(target);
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
      // The page or a person may move the focus or the selection before the insert arrives: the text would go beside what
      // is there, or into another field. What a person types meanwhile is not the insert and passes.
      var windows = windowsAround(el.ownerDocument.defaultView);
      var wanted = plain(args.text);
      var guard = function(event) {
        var ours = wanted === "" ? /^delete/.test(event.inputType)
          : event.inputType === "insertText" && (typeof event.data !== "string" || plain(event.data) === wanted);
        if (!ours) return;
        // A frame without the focus still has an active element of its own, so the document has to be the same one.
        var here = event.target && event.target.ownerDocument === el.ownerDocument;
        if (here && check() === null && isAllSelected(el)) { pin.letGo(); return; }
        event.preventDefault();
        event.stopImmediatePropagation();
      };
      pin.letGo = function() {
        windows.forEach(function(at) {
          // A frame that went to another site refuses this, and its listener went with its old document.
          try { at.removeEventListener("beforeinput", guard, true); } catch (_) {}
        });
      };
      windows.forEach(function(at) { at.addEventListener("beforeinput", guard, true); });
      setTimeout(pin.letGo, 5000);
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
