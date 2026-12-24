(function (sweep, fromStart) {
  // Every value a sensitive field of this document held, for masking what the page logged before the
  // console was on. Runs in the isolated world, so the page cannot see or change it.
  var KEY = "__goat2_sensitive_history__";
  if (globalThis[KEY]) return;
  var MAX_VALUES = 1024, MAX_CHARS = 1048576, MAX_FIELDS = 500;
  var LOOK_MS = 100, FULL_MS = 1000, FULL_COST_FACTOR = 50;
  var values = new Set(), chars = 0, complete = true;
  var last = new WeakMap(), fullAt = -Infinity, cost = 0;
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
  }
  // Plain fields are compared on every look. Shadow roots, frames and editable elements are only seen
  // by the full read, which runs at most 1/50 of the time.
  function look() {
    if (fieldsChanged() || performance.now() - fullAt >= Math.max(FULL_MS, cost * FULL_COST_FACTOR)) readAll();
  }
  function onEvent(event) {
    var from = event.composedPath()[0];
    // A field in a shadow root is in neither list.
    if (from instanceof Node && from.getRootNode() instanceof ShadowRoot) readAll();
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
    at: fromStart ? 0 : Date.now(),
    read: function () { readAll(); return { values: Array.from(values), complete: complete }; }
  };
  look();
})
