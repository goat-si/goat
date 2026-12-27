(function(args, node) {
  // node is the element itself when the host resolved it (a closed shadow root's element has no walker id).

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

  var el = node || lookupId(args.backendNodeId);
  if (!el || !args.text) return "not_found";
  var needle = args.text;
  var occurrence = args.occurrence;
  var prefix = args.prefix;
  var suffix = args.suffix;
  var mode = args.selection;

  function findMatch(haystack) {
    var count = 0;
    var from = 0;
    while (from <= haystack.length) {
      var idx = haystack.indexOf(needle, from);
      if (idx === -1) return null;
      var prefixOk = !prefix || (idx >= prefix.length && haystack.slice(idx - prefix.length, idx) === prefix);
      var end = idx + needle.length;
      var suffixOk = !suffix || haystack.slice(end, end + suffix.length) === suffix;
      if (prefixOk && suffixOk) {
        if (count === occurrence) return { start: idx, end: end };
        count += 1;
      }
      from = idx + 1;
    }
    return null;
  }

  if (typeof el.setSelectionRange === "function" && typeof el.value === "string") {
    // An email, number or date input has no text selection: the browser answers null and throws on a write.
    if (el.selectionStart === null) return "field_mismatch";
    var found = findMatch(el.value);
    if (!found) return "not_found";
    if (typeof el.focus === "function") el.focus();
    var start = mode === "cursor_after" ? found.end : found.start;
    var end = mode === "cursor_before" ? found.start : found.end;
    try {
      el.setSelectionRange(start, end);
    } catch (_) {
      return "field_mismatch";
    }
    return "ok";
  }

  var doc = el.ownerDocument;
  var walker = doc.createTreeWalker(el, NodeFilter.SHOW_TEXT);
  var segments = [];
  var fullParts = [];
  var fullLen = 0;
  var current = walker.nextNode();
  while (current) {
    var val = current.nodeValue || "";
    segments.push({ node: current, start: fullLen, end: fullLen + val.length });
    fullParts.push(val);
    fullLen += val.length;
    current = walker.nextNode();
  }
  var full = fullParts.join("");
  var match = findMatch(full);
  if (!match) return "not_found";
  function locate(offset) {
    for (var i = 0; i < segments.length; i += 1) {
      var seg = segments[i];
      if (offset >= seg.start && offset <= seg.end) {
        return { node: seg.node, offset: offset - seg.start };
      }
    }
    var last = segments[segments.length - 1];
    return last ? { node: last.node, offset: last.end - last.start } : null;
  }
  var startPos = locate(mode === "cursor_after" ? match.end : match.start);
  var endPos = locate(mode === "cursor_before" ? match.start : match.end);
  if (!startPos || !endPos) return "not_found";
  var range = doc.createRange();
  range.setStart(startPos.node, startPos.offset);
  range.setEnd(endPos.node, endPos.offset);
  var sel = doc.defaultView.getSelection();
  if (!sel) return "not_found";
  sel.removeAllRanges();
  sel.addRange(range);
  return "ok";
})
