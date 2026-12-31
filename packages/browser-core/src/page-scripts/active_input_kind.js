(function(args, node) {
  function controlOf(el) {
    if (el.nodeType === 3) el = el.parentElement;
    if (!el || !el.isConnected || !el.ownerDocument?.defaultView) return null;
    if (el.isContentEditable || el.matches("input,textarea,select,button,a[href],[tabindex]")) return el;
    var label = el.closest("label");
    if (label?.control) return label.control;
    var control = el.closest("button,a[href],summary");
    if (control) return control;
    var fields = (el.shadowRoot || el).querySelectorAll('input:not([type=hidden]),textarea,select,button,[contenteditable]:not([contenteditable=false])');
    return fields.length === 1 ? fields[0] : el;
  }

  function holdsFocus(el) {
    var root = el.getRootNode();
    var active = root.activeElement;
    if (!active || (active === el.ownerDocument.body && !active.matches(":focus"))) return false;
    // A frame can remember its active field after the outer page took the focus back.
    for (;;) {
      var owner = root.nodeType === 11 ? root.host : root.defaultView?.frameElement;
      if (!owner) {
        if (!root.defaultView || (root.defaultView !== root.defaultView.top && !root.hasFocus())) return false;
        break;
      }
      root = owner.getRootNode();
      if (root.activeElement !== owner) return false;
    }
    if (active === el) return !el.shadowRoot?.activeElement;
    return el.isContentEditable && active.isContentEditable && (active.contains(el) || el.contains(active));
  }

  if (node || args) {
    var ref = node || globalThis.__goat2_isolated_reg__?.idToEl.get(args.backendNodeId);
    var target = ref instanceof WeakRef ? ref.deref() : ref;
    var control = target && controlOf(target);
    if (!control) return null;
    // A click handler can retarget a label or replace the only field in a wrapper.
    if (args?.key) {
      var pins = globalThis.__goat2_focus_targets__ ||= new WeakMap();
      if (args.pin) {
        pins.set(target, { key: args.key, control: new WeakRef(control) });
        return "pinned";
      }
      var pin = pins.get(target);
      if (!pin || pin.key !== args.key || pin.control.deref() !== control) return null;
    }
    if (!holdsFocus(control)) return null;
  }
  var e = control || document.activeElement;
  for (var depth = 0; e && depth < 32; depth += 1) {
    var inner = e.shadowRoot?.activeElement || e.contentDocument?.activeElement;
    if (!inner) break;
    e = inner;
  }
  if (e?.isContentEditable || e?.closest(".ProseMirror,.monaco-editor,.cm-editor,.ace_editor,.CodeMirror,[data-lexical-editor],[data-slate-editor],.DraftEditor-root,.ql-editor")) return "rich";
  return e?.tagName === "TEXTAREA" ? "textarea" : "input";
})
