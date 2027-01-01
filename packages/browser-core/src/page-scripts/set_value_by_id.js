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
  var tag = (el.tagName || "").toUpperCase();
  if (el.disabled || el.readOnly || !(tag === "INPUT" || tag === "TEXTAREA" || el.isContentEditable)) return "not_editable";
  // These hold no text a person could type.
  var NOT_TEXT = ["button", "submit", "reset", "checkbox", "radio", "file", "image", "hidden"];
  if (tag === "INPUT" && NOT_TEXT.indexOf(String(el.type || "").toLowerCase()) !== -1) return "not_editable";
  var text = typeof args.text === "string" && typeof args.text.normalize === "function" ? args.text.normalize("NFC") : args.text;
  // A code or rich text editor keeps its own document: its textarea only catches keys, so its value means nothing.
  var RICH_EDITOR = ".ProseMirror,.monaco-editor,.cm-editor,.ace_editor,.CodeMirror,[data-lexical-editor],[data-slate-editor],.DraftEditor-root,.ql-editor";
  if (el.isContentEditable || (typeof el.closest === "function" && el.closest(RICH_EDITOR))) {
    return "rich_editor";
  }
  // A date, time or number field empties itself on a value it cannot read. A detached field of its type tells first.
  if (tag === "INPUT" && String(text).trim() !== "") {
    var trial = el.ownerDocument.createElement("input");
    trial.type = el.type;
    trial.value = text;
    if (trial.value === "") return "invalid_value";
  }
  var win = el.ownerDocument && el.ownerDocument.defaultView;
  var ctor = tag === "INPUT" ? ((win && win.HTMLInputElement) || HTMLInputElement) : ((win && win.HTMLTextAreaElement) || HTMLTextAreaElement);
  var prev = el.value;
  // The "took" step of replace_field.js reads the field back and compares.
  var last = globalThis.__goat2_replace_pin__;
  if (last && last.letGo) last.letGo();
  globalThis.__goat2_replace_pin__ = { key: args.key, field: el, before: prev };
  Object.getOwnPropertyDescriptor(ctor.prototype, "value").set.call(el, text);
  if (el._valueTracker && typeof el._valueTracker.setValue === "function") el._valueTracker.setValue(prev);
  el.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
  el.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
  return "ok";
})
