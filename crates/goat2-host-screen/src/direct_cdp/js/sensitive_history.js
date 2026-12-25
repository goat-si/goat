(function (sweep, fromStart) {
  // Every value a sensitive field of this document held, for masking what the page logged before the
  // console was on. Runs in the isolated world, so the page cannot see or change it.
  var KEY = "__goat2_sensitive_history__";
  // The history of a window, or null when it has none or cannot be read. Elements and frames of the page can
  // have the same name, but only a history is the window's own property, and only a window of another origin
  // shows a frame as one.
  function historyOf(win) {
    try {
      void win.document.nodeType;
      return Object.prototype.hasOwnProperty.call(win, KEY) ? win[KEY] : null;
    } catch (_) { return null; }
  }
  if (historyOf(window)) return;
  var MAX_VALUES = 1024, MAX_CHARS = 1048576, MAX_FIELDS = 500;
  var LOOK_MS = 100, FULL_MS = 1000, FULL_COST_FACTOR = 50, MAX_GAPS = 64;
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
  // The document being watched, when it was last seen to be the current one, and the times nobody watched.
  var watched = null, watchedAt = 0, lists = [], gaps = [];

  function add(value) {
    if (values.has(value)) return;
    if (values.size >= MAX_VALUES || chars + value.length > MAX_CHARS) { complete = false; return; }
    values.add(value);
    chars += value.length;
  }
  // A frame that is removed takes its history along, so the nearest readable page around it that has a
  // history keeps a copy of everything: the values, the times that are not covered, and that a read was
  // not complete. The frames in between may have none: Chrome starts this script in a document only when
  // a script first needs it, and a document of another origin cannot be read.
  function above(tell) {
    try {
      for (var at = window; at.parent !== at;) {
        at = at.parent;
        var up = historyOf(at);
        if (up) { tell(up); return; }
      }
    } catch (_) {}
  }
  // Chrome may start this script in a page after it did in a frame, which then had nobody to tell. So a
  // history that starts asks every frame below it for what it has.
  function ask(win) {
    for (var i = 0; i < win.length; i += 1) {
      var below = historyOf(win[i]);
      if (below) below.tell(globalThis[KEY]);
      ask(win[i]);
    }
  }
  function tellAll(up) {
    values.forEach(up.share);
    gaps.forEach(function (gap) { up.skip(gap[0], gap[1]); });
    if (coveredFrom > 0) up.skip(0, coveredFrom);
    if (!complete) up.fail();
  }
  function share(value) {
    add(value);
    above(function (up) { up.share(value); });
  }
  function fail() {
    complete = false;
    above(function (up) { up.fail(); });
  }
  // What was logged in [from, to) may hold a value nobody saw. From 0, and when there are too many gaps
  // to keep, that is everything before to. When the clock was set back, no time can be told.
  function skip(from, to) {
    if (from >= to) { fail(); return; }
    // A frame may tell the same gap twice, once itself and once through a frame in between.
    var known = from > 0 && gaps.some(function (gap) { return gap[0] <= from && to <= gap[1]; });
    if (!known) {
      if (from > 0 && gaps.length < MAX_GAPS) gaps.push([from, to]);
      else { gaps = []; coveredFrom = Math.max(coveredFrom, to); }
    }
    above(function (up) { up.skip(from, to); });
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
  Object.defineProperty(globalThis, KEY, { configurable: true, value: {
    share: share,
    skip: skip,
    fail: fail,
    tell: tellAll,
    read: function () { follow(); readAll(); return { values: Array.from(values), complete: complete, at: coveredFrom, gaps: gaps }; }
  } });
  try { ask(window); } catch (_) { fail(); }
  look();
})
