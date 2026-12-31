(async function (args, node) {
  // Waits while something around an input's target carries it along too fast to hit. Answers null when the target is
  // gone, else "still", "moving" when it did not slow down within waitMs, or "changed": with pinned, a ref, the target
  // must still say after a wait what it said before. node is the element for a closed shadow root, else
  // args.backendNodeId names it.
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

  // Without what counts by itself: "5s ago", "in 0:30", "12:04:31", "9.4s", "45%", "12 MB", and a last "(5)".
  function wordsOf(text) {
    return (text || "")
      .replace(/\b\d+ ?[a-z]+ ago\b|\bin \d+(?::\d\d)*\b|\b\d{1,2}:\d\d:\d\d\b|\b\d+(?:\.\d+)? ?(?:%|(?:s(?:ec(?:ond)?s?)?|[kmgt]?i?b(?:\/s)?)\b)|\(\d{1,3}\)\s*$/gi, "")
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
  // The row of a repeated control: the outermost box around it that has another box of its kind beside it with such a
  // control inside. Else the dialog, article or list item around it. With it come the boxes in the row that belong to
  // other such controls.
  function rowOf(label) {
    var all = el.ownerDocument.getElementsByTagName(el.tagName);
    var row = null;
    var others = new Set();
    // A long text is no control's label, and reading it for every box around it takes long.
    var lettersLeft = el.textContent.length > 500 ? 0 : 200000;
    function isLike(one, other) {
      var names = Array.from(one.classList);
      return one.tagName === other.tagName && (names.length ? names.some(function (name) { return other.classList.contains(name); }) : !other.classList.length);
    }
    for (var i = 0; i < all.length && i < 4096 && lettersLeft > 0; i += 1) {
      var twin = all[i];
      if (twin === el || twin.childElementCount !== el.childElementCount || holds(twin, el)) continue;
      lettersLeft -= twin.textContent.length;
      if (labelOf(twin) !== label) continue;
      while (parentOf(twin) && !holds(parentOf(twin), el)) twin = parentOf(twin);
      others.add(twin);
      for (var own = el; parentOf(own) && parentOf(own) !== parentOf(twin); ) own = parentOf(own);
      if (own !== el && isLike(own, twin) && !(row && holds(row, own))) row = own;
    }
    return {
      box: row || el.closest('dialog,[role="dialog"],[role="alertdialog"],article,[role="article"],li,[role="listitem"],tr,[role="row"],[role="option"]'),
      others: others,
    };
  }
  // The texts of a row beside the control itself, others like it, and a layer over it.
  function textsIn(row) {
    var box = el.getBoundingClientRect();
    var layer = rootOf(el).elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
    if (layer && (holds(layer, el) || holds(el, layer))) layer = null;
    while (layer && parentOf(layer) && !holds(parentOf(layer), el)) layer = parentOf(layer);
    var beside = Array.from(row.others).concat(el, layer || []).filter(function (one) { return holds(row.box, one); });
    var texts = new Set();
    var walker = document.createTreeWalker(row.box, NodeFilter.SHOW_TEXT);
    for (var left = 512; left > 0 && walker.nextNode(); left -= 1) {
      var at = walker.currentNode;
      var words = wordsOf(at.data);
      if (words && !beside.some(function (one) { return holds(one, at); })) texts.add(words);
    }
    return texts;
  }
  function hasOther(texts, than) {
    return Array.from(texts).some(function (text) { return !than.has(text); });
  }
  // Text that only came or only went is a row that loads. Text in place of other text is another row.
  function isChanged(pin) {
    if (pin.label !== labelOf(el)) return true;
    if (!pin.row.box) return false;
    if (!holds(pin.row.box, el)) return true;
    var texts = textsIn(pin.row);
    return hasOther(texts, pin.texts) && hasOther(pin.texts, texts);
  }
  // The target and everything around it, through shadow roots and same-origin frames.
  var around = [];
  for (var at = el; at; ) {
    around.push(at);
    var win = at.ownerDocument.defaultView;
    at = slotOf(at) || parentOf(at) || rootOf(at).host || (win && win !== window ? win.frameElement : null);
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
  var pin = null;
  // A second try of the same request comes after a wait.
  var waited = false;
  if (args.pinned && (args.retries || moving.length)) {
    if (!reg.pins || reg.pins.request !== args.request) reg.pins = { request: args.request, of: new WeakMap() };
    pin = reg.pins.of.get(el);
    waited = !!pin;
    if (!pin) {
      pin = { label: labelOf(el) };
      pin.row = rowOf(pin.label);
      pin.texts = pin.row.box && textsIn(pin.row);
      reg.pins.of.set(el, pin);
    }
  }
  // One that has not begun yet shows its first position. A frame out of view begins none, and a page may start new ones
  // all the time.
  var beginning = moving.filter(function (animation) { return animation.pending; });
  var begun = performance.now() + 250;
  var until = performance.now() + args.waitMs;
  for (var boxes = []; moving.length; moving = carriers()) {
    beginning = beginning.filter(function (animation) { return animation.pending; });
    if (beginning.length && performance.now() < begun) boxes = [];
    boxes = boxes.slice(-2).concat(boxNow());
    if (boxes.length === 3) {
      // Where a target turns back, one of two frames in a row is still fast.
      if (isSlow(boxes[0], boxes[1]) && isSlow(boxes[1], boxes[2])) break;
      if (performance.now() >= until) return "moving";
      waited = true;
    }
    await nextFrame();
    if (isGone()) return null;
  }
  return pin && waited && isChanged(pin) ? "changed" : "still";
})
