(function(target, options) {
  // target is a walker id, or the element itself when the host resolved it (a closed shadow root's element,
  // the <iframe> around a frame). options.button hit-tests the point the click would land on (the TypeScript
  // twin is shared/clickTargetProbe.ts):
  //   {button}              refuse a covered target before the scroll, and a covered or clipped one after it
  //   {button, stay: true}  only answer {state, pinned, x, y} for where the target is now
  //   {inner: {x, y}}       the same answer for a point of the document inside the <iframe> `target`
  //   {fileInput: true}     a file input laid over its styled button counts as that button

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

  // The label of an enabled field passes a left click on, unless something in the label takes it, and so does a code
  // editor for its own textarea.
  function passesOn(el, hit) {
    if ((el.tagName !== "INPUT" && el.tagName !== "TEXTAREA") || el.matches(":disabled")) return false;
    var editor = el.tagName === "TEXTAREA" ? el.closest(EDITORS) : null;
    if (editor && editor.contains(hit)) return true;
    for (var node = hit, steps = 0; node && steps < 512; node = up(node), steps += 1) {
      if (node.nodeType !== 1) continue;
      if (String(node.tagName).toUpperCase() === "LABEL") return node.control === el;
      if (node.matches(INTERACTIVE_IN_LABEL)) return false;
    }
    return false;
  }

  // A transparent file input laid over the styled button that stands for it: a click there opens the chooser the
  // button means. One in a dialog, or further away than the button's own wrapper, is something else.
  function isButtonsFileInput(el, hit) {
    if (hit.tagName !== "INPUT" || hit.type !== "file" || hit.matches(":disabled")) return false;
    var dialog = 'dialog,[role="dialog"],[role="alertdialog"],[aria-modal="true"],[popover]';
    var wrapper = el;
    for (var hops = 0; !wrapper.contains(hit); hops += 1) {
      if (wrapper.matches(dialog) || hops >= 3) return false;
      wrapper = wrapper.parentElement;
      if (!wrapper || wrapper.matches("body,html")) return false;
    }
    for (var node = hit, steps = 0; node !== wrapper; node = node.parentElement, steps += 1) {
      if (!node || node.matches(dialog) || steps >= 3) return false;
    }
    return wrapper.querySelectorAll('input[type="file"]').length === 1;
  }

  // Whether the cover is a bar held at an edge (fixed to the viewport, sticky in its scroll container) that leaves
  // the middle free: a target scrolled there comes out from under it.
  function isPinnedToEdge(cover) {
    var win = cover.ownerDocument.defaultView;
    for (var node = cover, steps = 0; node && steps < 512; node = up(node), steps += 1) {
      if (node.nodeType !== 1) continue;
      var position = win.getComputedStyle(node).position;
      if (position !== "fixed" && position !== "sticky") continue;
      var view = { left: 0, top: 0, right: win.innerWidth, bottom: win.innerHeight };
      for (var around = position === "sticky" ? up(node) : null; around; around = up(around)) {
        if (around.nodeType !== 1 || around === around.ownerDocument.documentElement || around === around.ownerDocument.body) continue;
        if (/auto|scroll|hidden/.test(win.getComputedStyle(around).overflowY)) {
          view = around.getBoundingClientRect();
          break;
        }
      }
      var box = node.getBoundingClientRect();
      var middleX = (view.left + view.right) / 2;
      var middleY = (view.top + view.bottom) / 2;
      var atEdge = box.left <= view.left + 1 || box.top <= view.top + 1 || box.right >= view.right - 1 || box.bottom >= view.bottom - 1;
      return atEdge && !(box.left < middleX && box.right > middleX && box.top < middleY && box.bottom > middleY);
    }
    return false;
  }

  // Where a click at (x, y) of the element's own document lands.
  function hitTest(el, x, y, fileInput) {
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
    if (passesOn(el, hit)) return { state: "via_label" };
    if (fileInput && isButtonsFileInput(el, hit)) return { state: "visible" };
    if (isWithin(el, hit) || clippedBetween(el, null, x, y)) return { state: "not_in_viewport" };
    return { state: "occluded", pinned: isPinnedToEdge(hit) };
  }

  // The same through every same-origin frame around the element: each document must show the point on the frame.
  function landing(el, x, y, fileInput) {
    var found = hitTest(el, x, y, fileInput);
    var win = el.ownerDocument.defaultView;
    for (var depth = 0; win && win !== window && depth < 8; depth += 1) {
      if (found.state === "occluded" || found.state === "not_in_viewport") return found;
      var host = win.frameElement;
      var at = outOfFrame(host, x, y);
      if (!at) return { state: "unknown" };
      x = at.x;
      y = at.y;
      var around = hitTest(host, x, y, false);
      if (around.state !== "visible") return around;
      win = host.ownerDocument.defaultView;
    }
    return found;
  }

  function verdict(found, button) {
    if (found.state === "via_label") return button === "left" ? "visible" : "occluded";
    return found.state;
  }

  var opts = options || {};
  var el = typeof target === "number" ? lookupId(target) : target;
  if (!el || !el.isConnected || !el.ownerDocument || !el.ownerDocument.defaultView) return null;

  if (opts.inner) {
    var outer = outOfFrame(el, opts.inner.x, opts.inner.y);
    if (!outer) return null;
    var shown = hitTest(el, outer.x, outer.y, false);
    return { state: shown.state, pinned: shown.pinned === true, x: outer.x, y: outer.y };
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

  var center = measure();
  if (!center) return null;
  if (opts.button) {
    var before = landing(element, center.x, center.y, opts.fileInput);
    var now = verdict(before, opts.button);
    if (opts.stay) {
      var point = toTopViewport(element, center.x, center.y);
      return point && { state: now, pinned: before.pinned === true, x: point.x, y: point.y };
    }
    if (now === "occluded" && !before.pinned) return { blocked: "occluded" };
  }
  // A page's smooth scrolling would still be under way when the point is read.
  if (typeof element.scrollIntoView === "function") {
    element.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
  }
  center = measure();
  if (!center) return { hiddenAfterScroll: true };
  if (opts.button) {
    var after = verdict(landing(element, center.x, center.y, opts.fileInput), opts.button);
    if (after === "occluded" || after === "not_in_viewport") return { blocked: "scrolled_" + after };
  }
  return toTopViewport(element, center.x, center.y);
})
