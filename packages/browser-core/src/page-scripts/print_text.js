(function (limit) {
  // Everything a print can paint, as text: the whole DOM's text (hidden and print-only content
  // included), open shadow roots, same-origin frames and form values. Over `limit` characters
  // answers null so the caller refuses.
  try {
    // Printed text (text nodes, form values) and attribute text are kept apart, so an attribute
    // between two printed fragments never hides what the fragments spell together.
    var parts = [];
    var attrs = [];
    var size = 0;
    function addTo(list, text) {
      if (typeof text !== "string" || text.length === 0) return true;
      size += text.length + 1;
      if (size > limit) return false;
      list.push(text);
      return true;
    }
    function add(text) { return addTo(parts, text); }
    function addAttr(text) { return addTo(attrs, text); }
    function walk(root) {
      var walker = root.ownerDocument
        ? root.ownerDocument.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT)
        : root.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
      var node = walker.currentNode;
      while (node) {
        if (node.nodeType === 3) {
          if (!add(node.nodeValue)) return false;
        } else if (node.nodeType === 1) {
          var tag = node.tagName.toUpperCase();
          if ((tag === "INPUT" || tag === "TEXTAREA") && !add(node.value)) return false;
          if (!addAttr(node.getAttribute("alt")) || !addAttr(node.getAttribute("title")) || !addAttr(node.getAttribute("placeholder"))) return false;
          if (node.shadowRoot && !walk(node.shadowRoot)) return false;
          if (tag === "IFRAME" || tag === "FRAME") {
            var doc = null;
            try { doc = node.contentDocument; } catch (_) { doc = null; }
            if (doc && doc.documentElement && !walk(doc.documentElement)) return false;
          }
        }
        node = walker.nextNode();
      }
      return true;
    }
    if (!walk(document.documentElement)) return null;
    return { text: parts.join("\n"), attrs: attrs.join("\n") };
  } catch (_) {
    return null;
  }
})
