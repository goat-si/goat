(function (sweep, fromStart) {
  // Every value a sensitive field of this document held, for masking what the page logged before the
  // console was on. Runs in the isolated world, so the page cannot see or change it.
  var KEY = "__goat2_sensitive_history__";
  if (globalThis[KEY]) return;
  var MAX_VALUES = 1024, MAX_CHARS = 1048576, MAX_FIELDS = 500;
  var LOOK_MS = 100, FULL_MS = 1000, FULL_COST_FACTOR = 50;
  var values = new Set(), chars = 0, complete = true;
  // Full reads take from an allowance that grows with this share of the time, up to this much. A
  // change is read while any is left.
  var BURST_MS = 50, CHANGE_SHARE = 0.1;
  var last = new WeakMap(), fullAt = -Infinity, cost = 0, allowance = BURST_MS, countedAt = performance.now();
  var missed = false, coveredFrom = fromStart ? 0 : Date.now();
  var getters = ["HTMLInputElement", "HTMLTextAreaElement"].map(function (name) {
    var proto = globalThis[name] && globalThis[name].prototype;
    var found = proto && Object.getOwnPropertyDescriptor(proto, "value");
    return found && found.get;
  });
  var lists = [document.getElementsByTagName("input"), document.getElementsByTagName("textarea")];

  function add(value) {
    if (values.has(value)) return;
    if (values.size >= MAX_VALUES || chars + value.length > MAX_CHARS) { complete = false; return; }
    values.add(value);
    chars += value.length;
  }
  // A frame that is removed takes its history along, so the readable page around it keeps a copy.
  function share(value) {
    add(value);
    try {
      var up = window.parent !== window && window.parent[KEY];
      if (up) up.share(value);
    } catch (_) {}
  }
  function fieldsChanged() {
    var changed = false;
    for (var k = 0; k < lists.length; k += 1) {
      var count = Math.min(lists[k].length, MAX_FIELDS);
      for (var i = 0; i < count; i += 1) {
        try {
          var value = getters[k].call(lists[k][i]);
          if (value !== (last.get(lists[k][i]) || "")) { last.set(lists[k][i], value); changed = true; }
        } catch (_) {}
      }
    }
    return changed;
  }
  function readAll() {
    var start = performance.now();
    try {
      var found = sweep();
      found.values.forEach(share);
      if (!found.complete) complete = false;
    } catch (_) { complete = false; }
    fullAt = performance.now();
    cost = fullAt - start;
    allowance = Math.min(BURST_MS, allowance + (fullAt - countedAt) * CHANGE_SHARE) - cost;
    countedAt = fullAt;
    // A change went unread before this: what was logged until now may hold a value nobody saw.
    if (missed) { missed = false; coveredFrom = Date.now(); }
  }
  function readChange() {
    if (allowance + (performance.now() - countedAt) * CHANGE_SHARE > 0) readAll();
    else missed = true;
  }
  // Plain fields are compared on every look. Shadow roots, frames and editable elements are only seen
  // by the full read, which runs at most 1/50 of the time without a change.
  function look() {
    if (fieldsChanged()) readChange();
    else if (performance.now() - fullAt >= Math.max(FULL_MS, cost * FULL_COST_FACTOR)) readAll();
  }
  // Whether the field an event comes from has another value now. The lists hold neither the fields in
  // shadow roots nor editable elements.
  function targetChanged(from) {
    if (!(from instanceof Element)) return false;
    var value, field = from;
    if (from.isContentEditable) {
      while (field.parentElement && field.parentElement.isContentEditable) field = field.parentElement;
      value = field.textContent;
    } else {
      try { value = getters[from instanceof HTMLTextAreaElement ? 1 : 0].call(from); } catch (_) { return false; }
    }
    if (value === (last.get(field) || "")) return false;
    last.set(field, value);
    return true;
  }
  function onEvent(event) {
    if (targetChanged(event.composedPath()[0])) readChange();
    else look();
  }
  ["input", "change", "focusin", "focusout", "keydown", "pointerdown", "click", "submit", "pagehide"].forEach(function (type) {
    window.addEventListener(type, onEvent, { capture: true, passive: true });
  });
  document.addEventListener("DOMContentLoaded", look, { once: true });
  // Runs before the next inline script, so a value from the markup is seen before a script clears it.
  new MutationObserver(look).observe(document, { subtree: true, childList: true });
  setInterval(look, LOOK_MS);
  globalThis[KEY] = {
    share: share,
    read: function () { readAll(); return { values: Array.from(values), complete: complete, at: coveredFrom }; }
  };
  look();
})
