(function(args, node) {
  // Typing at a canvas. It takes keys itself, or through the page or an element around it, or it opens a field when it is
  // clicked. "before" comes before the click, "after" says what takes the text, and "holds" comes before each key: what
  // had the focus after the click gets all of the text or none. This runs in the document of the canvas, so a frame
  // answers for itself. Without a node it is about the canvas that has the keyboard. The scope around this script brings the field helpers and isSecretField.
  var KEY = "__goat2_canvas_focus__";
  var OPENS_WITHIN_MS = 100;
  // Space or Enter in the text would press one of these.
  var PRESSED = "a,button,summary,label,[role=button],[role=link],[role=menuitem],[role=tab],[role=switch]";
  var doc = node ? node.ownerDocument : document;
  var state = globalThis[KEY] || (globalThis[KEY] = { opened: new WeakMap(), at: null });

  function focused() {
    var active = (node && node.getRootNode().activeElement) || doc.activeElement;
    while (active && active.shadowRoot && active.shadowRoot.activeElement) active = active.shadowRoot.activeElement;
    return active || doc.body;
  }
  function isAround(el) {
    for (var at = node; at; at = at.parentNode || at.host) if (at === el) return true;
    return false;
  }
  function surfaceOf(el) {
    if (!doc.hasFocus()) return "focus_mismatch";
    var isField = isNative(el) ? takesText(el) && !el.readOnly : el.isContentEditable;
    if (!isField) return el === node || el === doc.body || (isAround(el) && !el.matches(PRESSED)) ? "canvas" : "focus_mismatch";
    if (isSecretField(el)) return "redaction_refused";
    // A field that had the focus before the click and still has it is not the canvas's, unless an earlier click opened it.
    if (el === state.at.before && state.opened.get(node) !== el) return "focus_mismatch";
    return !isNative(el) ? "rich_editor" : el.tagName === "TEXTAREA" ? "native_textarea" : "native_input";
  }

  if (args.phase === "before") {
    if (state.at) state.at.stop();
    var next = { key: args.key, before: focused(), accepted: null, stop: function() { win.removeEventListener("pointerdown", press, true); } };
    // The page may move the focus until the click arrives.
    var win = doc.defaultView;
    var press = function(event) { if (event.isTrusted) { next.before = focused(); next.stop(); } };
    win.addEventListener("pointerdown", press, true);
    state.at = next;
    return "ok";
  }
  var at = state.at;
  if (!at || at.key !== args.key) return "gone";
  if (args.phase === "holds") return doc.hasFocus() && focused() === at.accepted ? "ok" : "focus_mismatch";

  at.stop();
  if (!node) {
    at.accepted = focused();
    return doc.hasFocus() && at.accepted.tagName === "CANVAS" ? "canvas" : "focus_mismatch";
  }
  return (async function() {
    // The canvas may open its field a moment after the click.
    var until = performance.now() + OPENS_WITHIN_MS;
    var surface = surfaceOf(focused());
    while ((surface === "canvas" || surface === "focus_mismatch") && performance.now() < until) {
      await wait(10);
      surface = surfaceOf(focused());
    }
    at.accepted = focused();
    surface = surfaceOf(at.accepted);
    if (surface !== "canvas" && surface !== "focus_mismatch" && surface !== "redaction_refused") state.opened.set(node, at.accepted);
    return surface;
  })();
})
