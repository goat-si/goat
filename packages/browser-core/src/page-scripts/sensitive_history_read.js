(function () {
  // The history of this document and of every frame it can read. since: messages logged before that
  // time are not covered, because a document's history started late or is missing. gaps: [from, to) times
  // in between that are not covered either.
  var KEY = "__goat2_sensitive_history__";
  var out = { values: [], complete: true, since: 0, gaps: [] }, seen = new Set();
  function visit(win, depth) {
    try { void win.document.nodeType; } catch (_) { return; }
    var history = win[KEY];
    if (!history || depth > 32) { out.since = Date.now(); if (!history) return; }
    var found = history.read();
    found.values.forEach(function (value) { if (!seen.has(value)) { seen.add(value); out.values.push(value); } });
    out.complete = out.complete && found.complete;
    out.since = Math.max(out.since, found.at);
    out.gaps = out.gaps.concat(found.gaps);
    for (var i = 0; i < win.frames.length; i += 1) visit(win.frames[i], depth + 1);
  }
  visit(window, 0);
  return out;
})
