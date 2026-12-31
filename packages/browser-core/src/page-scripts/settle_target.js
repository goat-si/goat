(async function (args, node) {
  // Answers null when an input's target is gone, else "still", "settled" when its point has to be read again, "moving"
  // when it did not settle within waitMs, or "changed". node is the element for a closed shadow root, else
  // args.backendNodeId names it. With pinned, a ref, it must still say after a wait what it said before. last comes
  // after the scroll. check only compares.
  var REG_KEY = "__goat2_isolated_reg__";
  var reg = globalThis[REG_KEY];
  if (!reg || !(reg.elToId instanceof WeakMap) || !(reg.idToEl instanceof Map)) {
    reg = { elToId: new WeakMap(), idToEl: new Map(), nextId: 1 };
    globalThis[REG_KEY] = reg;
  }
  var ref = node || reg.idToEl.get(args.backendNodeId);
  var el = ref instanceof WeakRef ? ref.deref() : ref;
  if (el && el.nodeType === 3) el = el.parentElement;
  function isGone() {
    return !el || !el.isConnected || !el.ownerDocument.defaultView;
  }
  if (isGone()) return null;

  // A form can have a field named after a property or method of its own.
  function native(proto, name) {
    var get = Object.getOwnPropertyDescriptor(proto, name).get;
    return function (at) { return get.call(at); };
  }
  var parentOf = native(Node.prototype, "parentElement");
  var slotOf = native(Element.prototype, "assignedSlot");
  function rootOf(at) {
    return Node.prototype.getRootNode.call(at);
  }
  function holds(outer, inner) {
    return Node.prototype.contains.call(outer, inner);
  }

  // Without what counts by itself: "5s ago", "in 0:30", "12:04:31", and a last "(5)".
  function wordsOf(text) {
    return (text || "")
      .replace(/\b\d+ ?[a-z]+ ago\b|\bin \d+(?::\d\d)*\b|\b\d{1,2}:\d\d:\d\d\b|\b\d+ ?s(?:ec(?:ond)?s?)?\b|\(\d{1,3}\)\s*$/gi, "")
      .replace(/\s+/g, " ")
      .trim();
  }
  function labelOf(at) {
    var said = ["role", "aria-label", "title", "alt", "href"].map(function (name) {
      return wordsOf(at.getAttribute(name));
    });
    if (at.tagName === "INPUT" && /^(?:button|submit|reset)$/.test(at.type)) said.push(wordsOf(at.value));
    if (at.tagName !== "TEXTAREA" && at.tagName !== "SELECT" && !at.isContentEditable) said.push(wordsOf(at.textContent));
    return at.tagName + JSON.stringify(said);
  }
  // The row around a repeated control, or the dialog, article or list item around a single one.
  function rowOf(label) {
    var looksLeft = 2048;
    function hasTwin(around) {
      var all = Element.prototype.getElementsByTagName.call(around, el.tagName);
      for (var i = 0; i < all.length && looksLeft > 0; i += 1, looksLeft -= 1) {
        if (all[i] !== el && all[i].childElementCount === el.childElementCount && labelOf(all[i]) === label) return true;
      }
      return false;
    }
    var row = el;
    for (var around = parentOf(el); around; row = around, around = parentOf(around)) {
      if (hasTwin(around)) return row;
    }
    return el.closest('dialog,[role="dialog"],[role="alertdialog"],article,[role="article"],li,[role="listitem"],tr,[role="row"],[role="option"]');
  }
  // The texts of a row beside the control itself and beside a layer over it.
  function textsIn(row) {
    var box = el.getBoundingClientRect();
    var layer = rootOf(el).elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
    if (layer && (holds(layer, el) || holds(el, layer))) layer = null;
    while (layer && parentOf(layer) && !holds(parentOf(layer), el)) layer = parentOf(layer);
    var texts = new Set();
    var walker = document.createTreeWalker(row, NodeFilter.SHOW_TEXT);
    for (var left = 512; left > 0 && walker.nextNode(); left -= 1) {
      var at = walker.currentNode;
      var words = wordsOf(at.data);
      if (words && !holds(el, at) && !(layer && holds(layer, at))) texts.add(words);
    }
    return texts;
  }
  function hasOther(texts, than) {
    return Array.from(texts).some(function (text) { return !than.has(text); });
  }
  // Text that only came or only went is a row that loads. Text in place of other text is another row.
  function isChanged(pin) {
    if (pin.label !== labelOf(el)) return true;
    if (!pin.row) return false;
    if (!holds(pin.row, el)) return true;
    var texts = textsIn(pin.row);
    return hasOther(texts, pin.texts) && hasOther(pin.texts, texts);
  }
  var pin = null;
  if (args.pinned) {
    if (!reg.pins || reg.pins.request !== args.request) reg.pins = { request: args.request, of: new WeakMap() };
    pin = reg.pins.of.get(el);
    if (pin && !args.last) pin.waited = true;
    if (!pin) {
      pin = { label: labelOf(el), waited: false };
      pin.row = rowOf(pin.label);
      pin.texts = pin.row && textsIn(pin.row);
      reg.pins.of.set(el, pin);
    }
  }

  // Everything around the target, through shadow roots and same-origin frames, and the roots that hold animations.
  var around = new Set();
  var roots = new Set();
  for (var at = el; at; ) {
    around.add(at);
    roots.add(rootOf(at));
    roots.add(at.ownerDocument);
    var win = at.ownerDocument.defaultView;
    at = slotOf(at) || parentOf(at) || rootOf(at).host || (win && win !== window ? win.frameElement : null);
  }
  // Names in getKeyframes() that are no property, and properties that only repaint.
  var STAYS = /^(?:offset|computedOffset|easing|composite|opacity|visibility|filter|backdropFilter|fill|cursor|clipPath|zIndex|pointerEvents|color|.*Color|.*Shadow|(?:background|mask|stroke|outline|textDecoration).*)$/;
  var CARRIES = /^(?:transform|translate|rotate|scale|perspective|cssOffset|offset[A-Z].*)$/;
  // Whether an animation may move the target: one around it, or one elsewhere that takes space.
  function mayMove() {
    var looksLeft = 64;
    return Array.from(roots).some(function (root) {
      return root.getAnimations().some(function (animation) {
        var effect = animation.effect;
        if (animation.playState !== "running" || !animation.playbackRate || !effect || !effect.target) return false;
        if (Object.prototype.toString.call(animation.timeline) !== "[object DocumentTimeline]") return false;
        var carried = around.has(effect.target) && !effect.pseudoElement;
        if (!carried && (looksLeft -= 1) < 0) return true;
        return effect.getKeyframes().flatMap(Object.keys).some(function (name) {
          return !STAYS.test(name) && (carried || !CARRIES.test(name));
        });
      });
    });
  }
  function boxNow() {
    var box = el.getBoundingClientRect();
    var x = box.left;
    var y = box.top;
    for (var win = el.ownerDocument.defaultView; win && win !== window; win = win.parent) {
      var host = win.frameElement && win.frameElement.getBoundingClientRect();
      if (!host) break;
      x += host.left;
      y += host.top;
    }
    return { at: performance.now(), x: x + box.width / 2, y: y + box.height / 2, w: box.width / 2, h: box.height / 2 };
  }
  function nextFrame() {
    return new Promise(function (resolve) {
      requestAnimationFrame(resolve);
      setTimeout(resolve, 100);
    });
  }
  // A click at the middle would have hit the target all through the last three frames and at least 40 ms. It stays a
  // hit when the target goes on as fast for as long again, because the way back is as far as the way there.
  function holdsStill(boxes) {
    var now = boxes[boxes.length - 1];
    return boxes.length > 2 && now.at - boxes[0].at >= 40 && boxes.every(function (box) {
      return Math.abs(now.x - box.x) <= Math.min(box.w, now.w) && Math.abs(now.y - box.y) <= Math.min(box.h, now.h);
    });
  }
  async function settle() {
    var from = reg.settledAt;
    var now = boxNow();
    var scrolled = args.last && from && from.el.deref() === el && (from.x !== now.x || from.y !== now.y);
    if (scrolled) {
      // What a page starts when it is scrolled runs from the second frame on.
      await nextFrame();
      await nextFrame();
    }
    if (!mayMove()) return scrolled ? "settled" : "still";
    var until = performance.now() + args.waitMs;
    for (var boxes = []; ; await nextFrame()) {
      if (isGone()) return null;
      boxes.push(boxNow());
      while (boxes.length > 3 && boxes[boxes.length - 1].at - boxes[1].at >= 40) boxes.shift();
      if (holdsStill(boxes)) return "settled";
      if (performance.now() >= until) return "moving";
      if (pin) pin.waited = true;
    }
  }
  // A hidden page draws no frames, so nothing on it moves.
  var state = args.check || document.hidden ? "still" : await settle();
  if (isGone()) return null;
  if (pin && pin.waited && isChanged(pin)) return "changed";
  // The input follows. What it changes is no reason to refuse the next one of this request.
  if (pin && args.last && state === "still") reg.pins.of.delete(el);
  var box = boxNow();
  reg.settledAt = { el: new WeakRef(el), x: box.x, y: box.y };
  return state;
})
