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
  if (!el) return "field_mismatch";
  if (el.disabled === true || (typeof el.getAttribute === "function" && el.getAttribute("aria-disabled") === "true")) {
    return "disabled_input";
  }
  var tag = (el.tagName || "").toUpperCase();
  if (tag === "TEXTAREA" || tag === "SELECT") return "field_mismatch";
  if (tag === "INPUT") {
    var inputType = (el.getAttribute("type") || "text").toLowerCase();
    if (inputType === "file") {
      // Chromium enumerates one directory for a webkitdirectory input and takes plain files for any other.
      if (el.hasAttribute("webkitdirectory") !== (args.directory === true)) return "params_not_allowed";
      if (args.fileCount > 1 && !el.multiple) return "params_not_allowed";
      return el;
    }
    if (inputType === "button" || inputType === "image") return "not_file_input";
    return "field_mismatch";
  }
  return "not_file_input";
})
