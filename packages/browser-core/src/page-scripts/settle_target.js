(async function (args, node) {
  // Waits while something around an input's target carries it along too fast to hit. Answers null when the target is
  // gone, else "still", "moving" when it did not slow down within waitMs, or "changed": with pinned, a ref, the page must
  // say the same after a wait. node is the element for a closed shadow root, else args.backendNodeId names it.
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

  // The target and everything around it, through shadow roots and same-origin frames. A form can have a field named
  // after a property or method of its own.
  function native(proto, name) {
    var get = Object.getOwnPropertyDescriptor(proto, name).get;
    return function (at) { return get.call(at); };
  }
  var parentOf = native(Node.prototype, "parentElement");
  var slotOf = native(Element.prototype, "assignedSlot");
  var around = [];
  var roots = new Set();
  for (var at = el; at; ) {
    around.push(at);
    var root = Node.prototype.getRootNode.call(at);
    roots.add(root);
    var win = at.ownerDocument.defaultView;
    at = slotOf(at) || parentOf(at) || root.host || (win && win !== window ? win.frameElement : null);
  }

  // Names in getKeyframes() that are no property, and properties that only repaint.
  var STAYS = /^(?:offset|computedOffset|easing|composite|opacity|visibility|filter|backdropFilter|fill|cursor|clipPath|zIndex|pointerEvents|color|.*Color|.*Shadow|(?:background|mask|stroke|outline|textDecoration).*)$/;
  function carriers() {
    return around.flatMap(function (one) {
      return Element.prototype.getAnimations.call(one).filter(function (animation) {
        if (animation.playState !== "running" || !animation.playbackRate || !animation.effect) return false;
        if (Object.prototype.toString.call(animation.timeline) !== "[object DocumentTimeline]") return false;
        return animation.effect.getKeyframes().flatMap(Object.keys).some(function (name) { return !STAYS.test(name); });
      });
    });
  }

  // Tells later whether words, labels or values of the page gave way to others. What only came is a page that loads, and
  // a clock may tick.
  function watchWords() {
    function calm(text) {
      return (text || "").replace(/\b\d{1,2}:\d\d:\d\d\b/g, "0:00:00").trim();
    }
    function wordsIn(nodes) {
      return calm(Array.from(nodes, function (one) { return one.textContent; }).join(" "));
    }
    function isReplaced(change) {
      if (change.type === "attributes") return Boolean(calm(change.oldValue)) && change.oldValue !== change.target.getAttribute(change.attributeName);
      if (change.type === "characterData") return Boolean(calm(change.oldValue)) && calm(change.oldValue) !== calm(change.target.data);
      var gone = wordsIn(change.removedNodes);
      if (gone && gone !== wordsIn(change.addedNodes)) return true;
      return Array.from(change.removedNodes).some(function (one) {
        return one.nodeType === 1 && (one.matches("img,input,textarea,select") || one.querySelector("img,input,textarea,select"));
      });
    }
    var replaced = false;
    var observer = new MutationObserver(function (changes) { replaced = replaced || changes.some(isReplaced); });
    var values = new Map();
    roots.forEach(function (root) {
      observer.observe(root, {
        subtree: true, childList: true, characterDataOldValue: true, attributeOldValue: true,
        attributeFilter: ["alt", "aria-label", "href", "placeholder", "src", "title", "value"],
      });
      root.querySelectorAll("input,textarea,select").forEach(function (field) { values.set(field, field.value); });
    });
    return function () {
      replaced = replaced || observer.takeRecords().some(isReplaced);
      observer.disconnect();
      values.forEach(function (value, field) { if (value && field.value !== value) replaced = true; });
      return replaced;
    };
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
    // Animations move once a frame, however late in it this runs.
    return { at: document.timeline.currentTime || 0, x: x + box.width / 2, y: y + box.height / 2, w: box.width, h: box.height };
  }
  function nextFrame() {
    return new Promise(function (resolve) {
      requestAnimationFrame(resolve);
      setTimeout(resolve, 100);
    });
  }
  // Whether a click at the middle still hits the target 16 ms later. A link around floating content has no size.
  function isSlow(from, to) {
    var share = 16 / Math.max(to.at - from.at, 1);
    return Math.abs(to.x - from.x) * share <= Math.max(to.w / 2, 8) && Math.abs(to.y - from.y) * share <= Math.max(to.h / 2, 8);
  }

  // A hidden page draws no frames, so nothing on it moves.
  var moving = document.hidden ? [] : carriers();
  if (!moving.length) return "still";
  var wordsChanged = args.pinned ? watchWords() : null;
  var waited = false;
  var began = performance.now();
  // An animation that has not begun shows its first position, and one that is short may start slowly. Those that are there
  // now are let begin and end. A frame out of view begins none.
  function holdsBack(animation) {
    var passed = performance.now() - began;
    if (animation.pending) return passed < 250;
    var timing = animation.effect.getComputedTiming();
    var left = (timing.endTime - timing.localTime) / Math.abs(animation.playbackRate);
    return animation.playState === "running" && left <= 500 && passed < 1000;
  }
  var first = moving;
  for (var boxes = []; moving.length; moving = carriers()) {
    first = first.filter(holdsBack);
    if (first.length) {
      waited = true;
    } else {
      boxes = boxes.slice(-2).concat(boxNow());
      if (boxes.length === 3) {
        // Where a target turns back, one of two frames in a row is still fast.
        if (isSlow(boxes[0], boxes[1]) && isSlow(boxes[1], boxes[2])) break;
        if (performance.now() - began >= args.waitMs) return "moving";
        waited = true;
      }
    }
    await nextFrame();
    if (isGone()) return null;
  }
  return wordsChanged && wordsChanged() && waited ? "changed" : "still";
})
