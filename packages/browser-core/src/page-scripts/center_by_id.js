(function(target, options) {
  // target is a walker id, or the element itself when the host resolved it (a closed shadow root's element,
  // the <iframe> around a frame). options.button hit-tests the point the click would land on:
  //   {button}              refuse a covered target before the scroll, and a covered or clipped one after it
  //   {button, stay: true}  only answer {state, pinned, x, y} for where the target is now
  //                         button "any" also answers via_label, which only a left click passes on
  //   {at: {x, y}}          with stay: tests this point of the top viewport in place of the center
  //   {inner: {x, y}}       the same answer for a point of the document inside the <iframe> `target`
  //   {into: {x, y}}        the same for a point of the document around it, with x and y in the document inside
  //   {fileInput: true}     a file input laid over its styled button counts as that button
  //   {dialogs: true}       a dialog at an edge covers the target like any other layer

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

  // A point of the document inside `host`, in the viewport of the document around it.
  function outOfFrame(host, x, y) {
    if (!host || !host.offsetWidth || !host.offsetHeight) return null;
    var win = host.ownerDocument.defaultView;
    if (!win) return null;
    var box = host.getBoundingClientRect();
    var style = win.getComputedStyle(host);
    return {
      x: box.left + (host.clientLeft + (parseFloat(style.paddingLeft) || 0) + x) * (box.width / host.offsetWidth),
      y: box.top + (host.clientTop + (parseFloat(style.paddingTop) || 0) + y) * (box.height / host.offsetHeight),
    };
  }

  // Points are in the viewport of this session's top document; an element in a same-origin frame is
  // moved out through every frame around it.
  function toTopViewport(node, x, y) {
    var win = node.ownerDocument.defaultView;
    for (var depth = 0; win && win !== window && depth < 8; depth += 1) {
      var host = win.frameElement;
      var at = outOfFrame(host, x, y);
      if (!at) return null;
      x = at.x;
      y = at.y;
      win = host.ownerDocument.defaultView;
    }
    return win === window ? { x: Math.round(x), y: Math.round(y) } : null;
  }

  // The reverse: a point of the document around `host`, in the viewport of the document inside.
  function intoFrame(host, x, y) {
    var origin = outOfFrame(host, 0, 0);
    var box = host.getBoundingClientRect();
    if (!origin || !(box.width > 0 && box.height > 0)) return null;
    return { x: (x - origin.x) / (box.width / host.offsetWidth), y: (y - origin.y) / (box.height / host.offsetHeight) };
  }

  // A point of the top viewport, in the viewport of the document the node is in.
  function fromTopViewport(node, x, y) {
    var hosts = [];
    for (var win = node.ownerDocument.defaultView; win && win !== window; win = hosts[0].ownerDocument.defaultView) {
      if (!win.frameElement || hosts.length >= 8) return null;
      hosts.unshift(win.frameElement);
    }
    var at = { x: x, y: y };
    for (var i = 0; at && i < hosts.length; i += 1) at = intoFrame(hosts[i], at.x, at.y);
    return at;
  }

  // A form answers for a field named "matches" in place of its own method.
  function is(el, selector) {
    return Element.prototype.matches.call(el, selector);
  }

  var INTERACTIVE_IN_LABEL =
    "a[href],button,input,select,textarea,summary,iframe,embed,object,img[usemap],audio[controls],video[controls],[tabindex],[contenteditable]:not([contenteditable=false]),[role=button],[role=link],[role=checkbox],[role=radio],[role=switch],[role=tab],[role=option],[role=menuitem],[role=combobox],[role=textbox]";

  function up(node) {
    return node.assignedSlot || node.parentNode || node.host || null;
  }

  function isWithin(node, ancestor) {
    for (var steps = 0; node && steps < 512; node = up(node), steps += 1) if (node === ancestor) return true;
    return false;
  }

  // What takes a click at (x, y) of the element's own document, down through open shadow roots and through the
  // closed ones the element itself is in.
  function deepestAt(el, x, y) {
    var closed = [];
    for (var root = el.getRootNode(); root && root.host && closed.length < 32; root = root.host.getRootNode()) closed.push(root);
    var hit = el.ownerDocument.elementFromPoint(x, y);
    for (var depth = 0; hit && depth < 32; depth += 1) {
      var inside = hit.shadowRoot;
      for (var i = 0; !inside && i < closed.length; i += 1) if (closed[i].host === hit) inside = closed[i];
      var inner = inside ? inside.elementFromPoint(x, y) : null;
      if (!inner || inner === hit) break;
      hit = inner;
    }
    return hit;
  }

  function clippedBetween(el, stop, x, y) {
    var win = el.ownerDocument.defaultView;
    for (var node = up(el), steps = 0; node && node !== stop && steps < 512; node = up(node), steps += 1) {
      if (node.nodeType !== 1) continue;
      var style = win.getComputedStyle(node);
      if (style.overflowX === "visible" && style.overflowY === "visible") continue;
      var box = node.getBoundingClientRect();
      if (x < box.left || x >= box.right || y < box.top || y >= box.bottom) return true;
    }
    return false;
  }

  // The code editors that draw their text over the textarea that takes their keys.
  var EDITORS = ".monaco-editor,.ace_editor,.CodeMirror";

  // A file input drawn over its own label opens the chooser the label means.
  function isLabelsFileInput(el, hit) {
    if (hit.tagName !== "INPUT" || hit.type !== "file" || hit.matches(":disabled")) return false;
    for (var node = el, steps = 0; node && steps < 512; node = up(node), steps += 1) {
      if (node.nodeType !== 1) continue;
      if (String(node.tagName).toUpperCase() === "LABEL") return node.control === hit;
      if (is(node, INTERACTIVE_IN_LABEL)) return false;
    }
    return false;
  }

  // The label of an enabled field passes a left click on, unless something in the label takes it, and so does a code
  // editor for its own textarea.
  function passesOn(el, hit) {
    if (isLabelsFileInput(el, hit)) return true;
    if ((el.tagName !== "INPUT" && el.tagName !== "TEXTAREA") || el.matches(":disabled")) return false;
    var editor = el.tagName === "TEXTAREA" ? el.closest(EDITORS) : null;
    if (editor && editor.contains(hit)) return true;
    for (var node = hit, steps = 0; node && steps < 512; node = up(node), steps += 1) {
      if (node.nodeType !== 1) continue;
      if (String(node.tagName).toUpperCase() === "LABEL") return node.control === el;
      if (is(node, INTERACTIVE_IN_LABEL)) return false;
    }
    return false;
  }

  // A layer that asks for an answer first.
  var DIALOG = 'dialog,[role="dialog"],[role="alertdialog"],[aria-modal="true"],[popover]';

  // A transparent file input laid over the styled button that stands for it: a click there opens the chooser the
  // button means. One in a dialog, or further away than the button's own wrapper, is something else.
  function isButtonsFileInput(el, hit) {
    if (hit.tagName !== "INPUT" || hit.type !== "file" || hit.matches(":disabled")) return false;
    var wrapper = el;
    for (var hops = 0; !wrapper.contains(hit); hops += 1) {
      if (wrapper.matches(DIALOG) || hops >= 3) return false;
      wrapper = wrapper.parentElement;
      if (!wrapper || wrapper.matches("body,html")) return false;
    }
    for (var node = hit, steps = 0; node !== wrapper; node = node.parentElement, steps += 1) {
      if (!node || node.matches(DIALOG) || steps >= 3) return false;
    }
    return wrapper.querySelectorAll('input[type="file"]').length === 1;
  }

  // How far the bar that covers el reaches in from each edge of the area it is pinned to (the viewport, or the
  // scroll container of a sticky one), or null for any other layer. The bar takes less than half of that area, so a
  // target scrolled to the middle of the rest comes out from under it. A small one may float near its edge.
  function pinnedInset(el, cover, dialogs) {
    var win = cover.ownerDocument.defaultView;
    var shared = new Set();
    for (var own = el, i = 0; own && i < 512; own = up(own), i += 1) shared.add(own);
    var bar = null;
    var position = "";
    for (var node = cover, steps = 0; node && !shared.has(node) && steps < 512; node = up(node), steps += 1) {
      if (node.nodeType !== 1) continue;
      if (dialogs && is(node, DIALOG)) return null;
      var held = win.getComputedStyle(node).position;
      if (held !== "fixed" && held !== "sticky") continue;
      bar = node;
      position = held;
    }
    if (!bar) return null;
    var area = areaAround(position === "sticky" ? bar : null, win);
    var box = bar.getBoundingClientRect();
    var width = area.right - area.left;
    var height = area.bottom - area.top;
    var across = box.height < height / 2 && (box.width >= box.height || box.width >= width / 2);
    if (!across && box.width >= width / 2) return null;
    var inset = { top: 0, right: 0, bottom: 0, left: 0 };
    var before = across ? box.top - area.top : box.left - area.left;
    var after = across ? area.bottom - box.bottom : area.right - box.right;
    var spans = across ? box.width >= width / 2 : box.height >= height / 2;
    if (position !== "sticky" && !spans && Math.min(before, after) > 32) return null;
    var side = across ? (before <= after ? "top" : "bottom") : before <= after ? "left" : "right";
    inset[side] = (across ? box.height : box.width) + Math.min(before, after);
    return inset[side] < (across ? height : width) / 2 ? inset : null;
  }

  // The visible part of the nearest scroll container around a node, or the viewport.
  function areaAround(node, win) {
    var view = { left: 0, top: 0, right: win.innerWidth, bottom: win.innerHeight };
    for (var around = node && up(node), steps = 0; around && steps < 512; around = up(around), steps += 1) {
      if (around.nodeType !== 1 || around === around.ownerDocument.documentElement || around === around.ownerDocument.body) continue;
      var style = win.getComputedStyle(around);
      if (style.overflowX === "visible" && style.overflowY === "visible") continue;
      var box = around.getBoundingClientRect();
      return { left: Math.max(0, box.left), top: Math.max(0, box.top), right: Math.min(view.right, box.right), bottom: Math.min(view.bottom, box.bottom) };
    }
    return view;
  }

  // Scroll snapping can undo the centering: moves each scroll container on until the target is clear of the bar.
  function scrollClear(el, inset) {
    var doc = el.ownerDocument;
    var win = doc.defaultView;
    for (var node = up(el), steps = 0; node && steps < 512; node = up(node), steps += 1) {
      if (node.nodeType !== 1) continue;
      var root = node === doc.scrollingElement;
      var style = win.getComputedStyle(node);
      if (!root && !/auto|scroll/.test(style.overflowX + style.overflowY)) continue;
      var box = root ? { left: 0, top: 0, right: win.innerWidth, bottom: win.innerHeight } : node.getBoundingClientRect();
      var own = el.getBoundingClientRect();
      var x = own.left + own.width / 2;
      var y = own.top + own.height / 2;
      var left = box.left + inset.left;
      var right = box.right - inset.right;
      var top = box.top + inset.top;
      var bottom = box.bottom - inset.bottom;
      var dx = x < left || x >= right ? x - (left + right) / 2 : 0;
      var dy = y < top || y >= bottom ? y - (top + bottom) / 2 : 0;
      if (dx || dy) node.scrollBy({ left: dx, top: dy, behavior: "instant" });
    }
  }

  // A page can break the check with a form field named like what it reads: then nothing stands in for the button.
  function standsIn(el, hit) {
    try {
      return isLabelsFileInput(el, hit) || isButtonsFileInput(el, hit);
    } catch (e) {
      return false;
    }
  }

  // Where a click at (x, y) of the element's own document lands.
  function hitTest(el, x, y, opts) {
    var win = el.ownerDocument.defaultView;
    var tag = String(el.tagName || "").toUpperCase();
    if (!win || tag === "OPTION" || tag === "AREA") return { state: "unknown" };
    // Without an area of its own, an anchor around floating content for example, there is nothing to cover.
    var box = el.getBoundingClientRect();
    if (!(box.width > 0 && box.height > 0)) return { state: "unknown" };
    if (!(x >= 0 && y >= 0 && x < win.innerWidth && y < win.innerHeight)) return { state: "not_in_viewport" };
    var hit = deepestAt(el, x, y);
    if (!hit) return { state: "not_in_viewport" };
    if (isWithin(hit, el)) return { state: "visible" };
    if (isWithin(el, hit) && !clippedBetween(el, hit, x, y)) return { state: "visible" };
    if (opts.fileInput && standsIn(el, hit)) return { state: "visible" };
    if (passesOn(el, hit)) return { state: "via_label" };
    if (isWithin(el, hit) || clippedBetween(el, null, x, y)) return { state: "not_in_viewport" };
    return { state: "occluded", inset: pinnedInset(el, hit, opts.dialogs) };
  }

  // The same through every same-origin frame around the element: each document must show the point on the frame. A
  // layer around the frame counts before a bar inside it, which scrolling clears.
  function landing(el, x, y, opts) {
    var found = hitTest(el, x, y, opts);
    var win = el.ownerDocument.defaultView;
    for (var depth = 0; win && win !== window && depth < 8; depth += 1) {
      if ((found.state === "occluded" && !found.inset) || found.state === "not_in_viewport") return found;
      var host = win.frameElement;
      var at = outOfFrame(host, x, y);
      if (!at) return found.inset ? found : { state: "unknown" };
      x = at.x;
      y = at.y;
      var around = hitTest(host, x, y, { dialogs: opts.dialogs });
      if (around.state !== "visible") return found.inset && (around.inset || around.state === "unknown") ? found : around;
      win = host.ownerDocument.defaultView;
    }
    return found;
  }

  function verdict(found, button) {
    if (found.state === "via_label" && button !== "any") return button === "left" ? "visible" : "occluded";
    return found.state;
  }

  var opts = options || {};
  var el = typeof target === "number" ? lookupId(target) : target;
  if (!el || !el.isConnected || !el.ownerDocument || !el.ownerDocument.defaultView) return null;

  if (opts.inner) {
    var outer = outOfFrame(el, opts.inner.x, opts.inner.y);
    if (!outer) return null;
    var shown = hitTest(el, outer.x, outer.y, { dialogs: opts.dialogs });
    return { state: shown.state, pinned: Boolean(shown.inset), x: outer.x, y: outer.y };
  }

  if (opts.into) {
    var held = hitTest(el, opts.into.x, opts.into.y, { dialogs: opts.dialogs });
    var inside = intoFrame(el, opts.into.x, opts.into.y);
    return inside && { state: held.state, pinned: Boolean(held.inset), x: inside.x, y: inside.y };
  }

  var isText = el.nodeType === 3;
  if (!isText && (el.nodeType !== 1 || typeof el.getBoundingClientRect !== "function")) return null;
  if (isText && (!el.parentElement || typeof el.ownerDocument.createRange !== "function")) return null;
  var range = isText ? el.ownerDocument.createRange() : null;
  if (range) range.selectNodeContents(el);
  var element = isText ? el.parentElement : el;
  function measure() {
    var box = (range || el).getBoundingClientRect();
    return box.width === 0 && box.height === 0 ? null : { x: box.left + box.width / 2, y: box.top + box.height / 2 };
  }

  // A given point stands for a target without any size too: what lies around its frame can still cover it.
  var center = (opts.stay && opts.at && fromTopViewport(element, opts.at.x, opts.at.y)) || measure();
  if (!center) return null;
  if (opts.button) {
    var before = landing(element, center.x, center.y, opts);
    var now = verdict(before, opts.button);
    if (opts.stay) {
      var point = toTopViewport(element, center.x, center.y);
      return point && { state: now, pinned: Boolean(before.inset), x: point.x, y: point.y };
    }
    if (now === "occluded" && !before.inset) return { blocked: "occluded" };
  }
  // A page's smooth scrolling would still be under way when the point is read.
  if (typeof element.scrollIntoView === "function") {
    element.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
  }
  center = measure();
  if (!center) return { hiddenAfterScroll: true };
  if (opts.button) {
    var landed = landing(element, center.x, center.y, opts);
    if (landed.inset) {
      scrollClear(element, landed.inset);
      center = measure();
      if (!center) return { hiddenAfterScroll: true };
      landed = landing(element, center.x, center.y, opts);
    }
    var after = verdict(landed, opts.button);
    if (after === "occluded" || after === "not_in_viewport") return { blocked: "scrolled_" + after };
  }
  return toTopViewport(element, center.x, center.y);
})
