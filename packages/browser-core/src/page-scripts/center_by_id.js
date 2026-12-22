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
    // A removed same-origin frame keeps its elements connected to a document nobody sees.
    if (!el || !el.isConnected || (el.ownerDocument && !el.ownerDocument.defaultView)) {
      reg.idToEl.delete(id);
      if (el) reg.elToId.delete(el);
      return null;
    }
    return el;
  }

  // Points are in the viewport of this session's top document; an element in a same-origin frame is
  // moved out through every frame around it.
  function toTopViewport(node, x, y) {
    var win = node.ownerDocument.defaultView;
    for (var depth = 0; win && win !== window && depth < 8; depth += 1) {
      var host = win.frameElement;
      if (!host || !host.offsetWidth || !host.offsetHeight) return null;
      win = host.ownerDocument.defaultView;
      if (!win) return null;
      var box = host.getBoundingClientRect();
      var style = win.getComputedStyle(host);
      x = box.left + (host.clientLeft + (parseFloat(style.paddingLeft) || 0) + x) * (box.width / host.offsetWidth);
      y = box.top + (host.clientTop + (parseFloat(style.paddingTop) || 0) + y) * (box.height / host.offsetHeight);
    }
    return win === window ? { x: Math.round(x), y: Math.round(y) } : null;
  }

  var el = lookupId(backendNodeId);
  if (!el) return null;
  if (el.nodeType === 3) {
    var doc = el.ownerDocument;
    if (typeof doc.createRange !== "function") return null;
    var range = doc.createRange();
    range.selectNodeContents(el);
    var preTextRect = range.getBoundingClientRect();
    if (preTextRect.width === 0 && preTextRect.height === 0) return null;
    if (el.parentElement && typeof el.parentElement.scrollIntoView === "function") {
      el.parentElement.scrollIntoView({ block: "center", inline: "center" });
    }
    var textRect = range.getBoundingClientRect();
    if (textRect.width === 0 && textRect.height === 0) return { hiddenAfterScroll: true };
    return toTopViewport(el, textRect.left + textRect.width / 2, textRect.top + textRect.height / 2);
  }
  if (el.nodeType !== 1 || typeof el.getBoundingClientRect !== "function") return null;
  var preRect = el.getBoundingClientRect();
  if (preRect.width === 0 && preRect.height === 0) return null;
  if (typeof el.scrollIntoView === "function") {
    el.scrollIntoView({ block: "center", inline: "center" });
  }
  var rect = el.getBoundingClientRect();
  if (rect.width === 0 && rect.height === 0) return { hiddenAfterScroll: true };
  return toTopViewport(el, rect.left + rect.width / 2, rect.top + rect.height / 2);
})
