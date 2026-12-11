(function(backendNodeId) {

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
    if (!el || !el.isConnected) {
      reg.idToEl.delete(id);
      if (el) reg.elToId.delete(el);
      return null;
    }
    return el;
  }

  var el = lookupId(backendNodeId);
  if (!el) return null;
  if (el.nodeType === 3) {
    if (typeof document.createRange !== "function") return null;
    var range = document.createRange();
    range.selectNodeContents(el);
    var preTextRect = range.getBoundingClientRect();
    if (preTextRect.width === 0 && preTextRect.height === 0) return null;
    if (el.parentElement && typeof el.parentElement.scrollIntoView === "function") {
      el.parentElement.scrollIntoView({ block: "center", inline: "center" });
    }
    var textRect = range.getBoundingClientRect();
    if (textRect.width === 0 && textRect.height === 0) return { hiddenAfterScroll: true };
    return { x: Math.round(textRect.left + textRect.width / 2), y: Math.round(textRect.top + textRect.height / 2) };
  }
  if (el.nodeType !== 1 || typeof el.getBoundingClientRect !== "function") return null;
  var preRect = el.getBoundingClientRect();
  if (preRect.width === 0 && preRect.height === 0) return null;
  if (typeof el.scrollIntoView === "function") {
    el.scrollIntoView({ block: "center", inline: "center" });
  }
  var rect = el.getBoundingClientRect();
  if (rect.width === 0 && rect.height === 0) return { hiddenAfterScroll: true };
  return { x: Math.round(rect.left + rect.width / 2), y: Math.round(rect.top + rect.height / 2) };
})
