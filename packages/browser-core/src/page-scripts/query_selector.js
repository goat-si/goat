(function(selector, asElement) {
  // Answers the walker id of the first match, or the element itself when the host asks for it. "li >> nth=-1" names
  // another match.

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

  var nth = 0;
  var at = selector.lastIndexOf(">>");
  if (at > 0 && /^\s*nth=-?\d{1,6}\s*$/.test(selector.slice(at + 2))) {
    nth = Number(selector.slice(selector.lastIndexOf("=") + 1));
    selector = selector.slice(0, at).trim();
  }
  var matches = [];
  function enough() { return nth >= 0 && matches.length > nth; }
  function look(root) {
    if (nth !== 0) matches = matches.concat(Array.from(root.querySelectorAll(selector)));
    else {
      var first = root.querySelector(selector);
      if (first) matches.push(first);
    }
  }
  try {
    look(document);
  } catch (e) {
    return null;
  }
  // Nothing in the page itself: look into open shadow roots and the frames of the page's own origin, the outer ones
  // first. page_wait.js looks into the same ones.
  var MAX_FRAME_DEPTH = 5;
  var MAX_ELEMENTS = 50000;
  function documentIn(el) {
    if (el.tagName !== "IFRAME" && el.tagName !== "FRAME") return null;
    try {
      var doc = el.contentDocument;
      return doc && doc.defaultView && doc.defaultView.origin === window.origin ? doc : null;
    } catch (_) {
      return null;
    }
  }
  var roots = [{ root: document, frames: 0 }];
  var looked = 0;
  var inPage = matches.length > 0;
  for (var i = 0; !inPage && !enough() && i < roots.length; i += 1) {
    var elements = roots[i].root.querySelectorAll("*");
    for (var j = 0; !enough() && j < elements.length; j += 1) {
      looked += 1;
      if (looked > MAX_ELEMENTS) return null;
      var doc = !elements[j].shadowRoot && roots[i].frames < MAX_FRAME_DEPTH ? documentIn(elements[j]) : null;
      var inside = elements[j].shadowRoot || doc;
      if (!inside) continue;
      look(inside);
      roots.push({ root: inside, frames: roots[i].frames + (doc ? 1 : 0) });
    }
  }
  var found = matches[nth < 0 ? matches.length + nth : nth];
  if (!found || !found.isConnected) return null;
  return asElement ? found : getOrAssignId(found);
})
