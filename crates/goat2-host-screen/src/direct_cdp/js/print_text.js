(function (limit) {
  // Everything a print can paint, as text: the whole DOM's text (hidden and print-only content
  // included), open shadow roots, same-origin frames and form values. Over `limit` characters
  // answers null so the caller refuses.
  try {
    var parts = [];
    var size = 0;
    function add(text) {
      if (typeof text !== "string" || text.length === 0) return true;
      size += text.length + 1;
      if (size > limit) return false;
      parts.push(text);
      return true;
    }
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
          if (!add(node.getAttribute("alt")) || !add(node.getAttribute("title")) || !add(node.getAttribute("placeholder"))) return false;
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
    return parts.join("\n");
  } catch (_) {
    return null;
  }
})
