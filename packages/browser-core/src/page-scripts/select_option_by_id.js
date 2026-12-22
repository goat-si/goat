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
  if (!el.tagName || el.tagName.toUpperCase() !== "SELECT") return "field_mismatch";
  if (el.disabled) return "field_mismatch";
  function isOptDisabled(opt) {
    return Boolean(opt.disabled || (typeof opt.closest === "function" && opt.closest("optgroup") && opt.closest("optgroup").disabled));
  }
  var options = Array.from(el.options || []);
  if (Array.isArray(args.values)) {
    if (args.values.length === 0) return "not_found";
    if (args.values.length > 1 && !el.multiple) return "not_multiple";
    var matched = [];
    for (var i = 0; i < args.values.length; i += 1) {
      var wanted = args.values[i];
      var found = options.find(function(opt) {
        if (opt.value === wanted) return true;
        var lbl = (opt.label || opt.textContent || "").trim();
        return lbl === wanted;
      });
      if (!found) return "not_found";
      if (isOptDisabled(found)) return "field_mismatch";
      matched.push(found);
    }
    if (el.multiple) {
      var set = new Set(matched);
      options.forEach(function(opt) { opt.selected = set.has(opt); });
    } else {
      matched[0].selected = true;
      el.value = matched[0].value;
    }
    el.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
    el.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
    return "ok";
  }
  var match = options.find(function(opt) {
    if (args.value !== null && opt.value === args.value) return true;
    if (args.label !== null) {
      var label = (opt.label || opt.textContent || "").trim();
      if (label === args.label) return true;
    }
    return false;
  });
  if (!match) return "not_found";
  if (isOptDisabled(match)) return "field_mismatch";
  match.selected = true;
  el.value = match.value;
  el.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
  el.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
  return "ok";
})
