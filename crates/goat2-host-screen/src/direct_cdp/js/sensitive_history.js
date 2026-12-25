(function (sweep, fromStart) {
  // Every value a sensitive field of this document held, for masking what the page logged before the
  // console was on. Runs in the isolated world, so the page cannot see or change it.
  var KEY = "__goat2_sensitive_history__", STORE = "__goat2_sensitive_store__";
  // Elements and frames of the page can have these names too, but are never the window's own properties.
  function has(win, name) { return Object.prototype.hasOwnProperty.call(win, name); }
  if (has(globalThis, KEY)) return;
  var MAX_VALUES = 1024, MAX_CHARS = 1048576, MAX_FIELDS = 500;
  var LOOK_MS = 100, FULL_MS = 1000, FULL_COST_FACTOR = 50, MAX_GAPS = 64;
  // Full reads take from an allowance that grows with this share of the time, up to this much. A
  // change is read while any is left.
  var BURST_MS = 50, CHANGE_SHARE = 0.1;
  var last = new WeakMap(), fullAt = -Infinity, cost = 0, allowance = BURST_MS, countedAt = performance.now();
  var missed = false;
  var getters = ["HTMLInputElement", "HTMLTextAreaElement"].map(function (name) {
    var proto = globalThis[name] && globalThis[name].prototype;
    var found = proto && Object.getOwnPropertyDescriptor(proto, "value");
    return found && found.get;
  });
  // The document being watched, when it was last seen to be the current one, and the times nobody watched.
  var watched = null, watchedAt = 0, lists = [];

  // What is known about a window: the values, the times [from, to) that are not covered, the time before
  // which nothing is, and whether that is everything. It lives in the window, not in a history: Chrome
  // starts this script in a document only when a script first needs one, which can be after a frame in it
  // held a value and is gone. Null when the window cannot be read.
  function storeOf(win) {
    try {
      void win.document.nodeType;
      if (!has(win, STORE)) {
        var empty = { values: new Set(), chars: 0, gaps: [], since: 0, complete: true };
        Object.defineProperty(win, STORE, { value: empty });
      }
      return win[STORE];
    } catch (_) { return null; }
  }
  var own = storeOf(window);
  // A frame that goes takes its own store along, so all windows around it that can be read get everything
  // too. One of another origin cannot, but the ones around that may.
  function tell(change) {
    change(own);
    for (var at = window; at && at.parent !== at;) {
      at = at.parent;
      var store = storeOf(at);
      if (store) change(store);
    }
  }
  function share(value) {
    tell(function (store) {
      if (store.values.has(value)) return;
      if (store.values.size >= MAX_VALUES || store.chars + value.length > MAX_CHARS) { store.complete = false; return; }
      store.values.add(value);
      store.chars += value.length;
    });
  }
  function fail() {
    tell(function (store) { store.complete = false; });
  }
  // What was logged in [from, to) may hold a value nobody saw. From 0, and when there are too many gaps
  // to keep, that is everything before to. When the clock was set back, no time can be told.
  function skip(from, to) {
    if (from >= to) { fail(); return; }
    tell(function (store) {
      if (from > 0 && store.gaps.length < MAX_GAPS) store.gaps.push([from, to]);
      else { store.gaps = []; store.since = Math.max(store.since, to); }
    });
  }
  function watch() {
    watched = document;
    lists = [document.getElementsByTagName("input"), document.getElementsByTagName("textarea")];
    // Runs before the next inline script, so a value from the markup is seen before a script clears it.
    new MutationObserver(look).observe(document, { subtree: true, childList: true });
  }
  // A frame keeps its window, and this script with it, when its first empty document makes way for one of
  // the same origin. The script does not start again there, so it moves on to the new document itself.
  function follow(atOnce) {
    if (document !== watched) {
      // Right after the switch a document without any element has not held a value yet: nobody missed
      // anything. Later it may have been emptied.
      var begun = !atOnce || Boolean(document.documentElement);
      watch();
      countedAt = performance.now();
      readAll();
      if (begun) {
        // A line from the millisecond of this read may be older than the read, so the gap ends with the
        // next one. Waiting for it (bounded) keeps what the page logs right after this out of the gap.
        var now = Date.now();
        for (var i = 0; i < 100000 && Date.now() === now; i += 1);
        skip(watchedAt, now + 1);
      }
      lookOften();
    }
    watchedAt = Date.now();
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
      if (!found.complete) fail();
    } catch (_) { fail(); }
    fullAt = performance.now();
    cost = fullAt - start;
    allowance = Math.min(BURST_MS, allowance + (fullAt - countedAt) * CHANGE_SHARE) - cost;
    countedAt = fullAt;
    // A change went unread before this: what was logged until now may hold a value nobody saw.
    if (missed) { missed = false; skip(0, Date.now() + 1); }
  }
  function readChange() {
    if (allowance + (performance.now() - countedAt) * CHANGE_SHARE > 0) readAll();
    else missed = true;
  }
  // Plain fields are compared on every look. Shadow roots, frames and editable elements are only seen
  // by the full read, which runs at most 1/50 of the time without a change.
  function look() {
    follow();
    if (fieldsChanged()) readChange();
    else if (performance.now() - fullAt >= Math.max(FULL_MS, cost * FULL_COST_FACTOR)) readAll();
  }
  var looking = 0;
  function lookOften() {
    clearInterval(looking);
    looking = setInterval(look, LOOK_MS);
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
    follow();
    // The last time the fields of a frame that is removed can be read.
    if (event.type === "pagehide") readAll();
    else if (targetChanged(event.composedPath()[0])) readChange();
    else look();
  }
  ["input", "change", "focusin", "focusout", "keydown", "pointerdown", "click", "submit", "pagehide", "readystatechange"].forEach(function (type) {
    window.addEventListener(type, onEvent, { capture: true, passive: true });
  });
  // The next document is there right after this event, and still without any field. The timer is the first
  // to see it: a look of the interval could come before it, and cannot tell that it is that early. In a
  // page that cancels the timer the gap lasts, and the interval rests, until the next event or read.
  window.addEventListener("pagehide", function () {
    clearInterval(looking);
    setTimeout(function () { follow(true); look(); lookOften(); }, 0);
  }, { capture: true });
  document.addEventListener("DOMContentLoaded", look, { once: true });
  watch();
  watchedAt = Date.now();
  lookOften();
  // Nobody watched this document before. Only the reader of this window asks for a late start.
  if (!fromStart) own.since = Math.max(own.since, Date.now());
  Object.defineProperty(globalThis, KEY, { configurable: true, value: {
    read: function () {
      follow();
      readAll();
      return { values: Array.from(own.values), complete: own.complete, at: own.since, gaps: own.gaps };
    }
  } });
  look();
})
