(async function (args, node) {
  // Whether a target is still the one its request began with, and whether it stands still.
  //   node             the element itself for a closed shadow root, else args.backendNodeId names it
  //   {token}          the document an earlier call answered for; another one answers "replaced"
  //   {request, pinned} a ref: what it says must stay the same for the whole request, else "changed"
  //   {last}           right before the input: compares only the target's own words
  //   {check}          compares, and does not wait for a movement
  // Answers null when the target is gone, else {state, token} with state "still", "settled" after a wait, "moving"
  // when it did not settle within waitMs, "changed" or "replaced".

  var REG_KEY = "__goat2_isolated_reg__";
  var reg = globalThis[REG_KEY];
  if (!reg || !(reg.elToId instanceof WeakMap) || !(reg.idToEl instanceof Map)) {
    reg = { elToId: new WeakMap(), idToEl: new Map(), nextId: 1 };
    globalThis[REG_KEY] = reg;
  }
  if (!reg.token) reg.token = performance.timeOrigin + ":" + Math.random();
  function answer(state) {
    return { state: state, token: reg.token };
  }
  if (args.token && args.token !== reg.token) return answer("replaced");
  var ref = node || reg.idToEl.get(args.backendNodeId);
  var el = ref instanceof WeakRef ? ref.deref() : ref;
  if (el && el.nodeType === 3) el = el.parentElement;
  if (!el || !el.isConnected || !el.ownerDocument.defaultView) return null;

  function up(at) {
    return at.assignedSlot || at.parentElement || (at.getRootNode() || {}).host || null;
  }
  function textOf(at) {
    return at.textContent.replace(/\b\d{1,2}:\d{2}:\d{2}\b/g, "").replace(/\s+/g, " ").trim();
  }
  function labelOf(at) {
    var said = ["role", "aria-label", "title", "placeholder", "alt", "href"].map(function (name) {
      return at.getAttribute(name);
    });
    if (at.tagName === "INPUT" && /^(?:button|submit|reset)$/.test(at.type)) said.push(at.value);
    if (at.tagName !== "TEXTAREA" && at.tagName !== "SELECT" && !at.isContentEditable) said.push(textOf(at));
    return at.tagName + JSON.stringify(said);
  }
  // What the row around a repeated control says, or the dialog, article or list item around a single one.
  function rowOf(label) {
    var looksLeft = 2048;
    function hasTwin(around) {
      var all = around.getElementsByTagName(el.tagName);
      for (var i = 0; i < all.length && looksLeft > 0; i += 1, looksLeft -= 1) {
        if (all[i] !== el && all[i].childElementCount === el.childElementCount && labelOf(all[i]) === label) return true;
      }
      return false;
    }
    var row = el;
    for (var around = el.parentElement; around; row = around, around = around.parentElement) {
      if (hasTwin(around)) return textOf(row);
    }
    var single = el.closest('dialog,[role="dialog"],[role="alertdialog"],article,[role="article"],li,[role="listitem"],tr,[role="row"],[role="option"]');
    return single ? textOf(single) : "";
  }
  if (args.pinned) {
    if (!reg.pins || reg.pins.request !== args.request) reg.pins = { request: args.request, of: new WeakMap() };
    var label = labelOf(el);
    var pin = reg.pins.of.get(el);
    if (pin && (pin.label !== label || (!args.last && pin.row !== rowOf(label)))) return answer("changed");
    if (!pin) reg.pins.of.set(el, { label: label, row: rowOf(label) });
  }
  // A hidden page draws no frames, so nothing on it moves.
  if (args.check || document.hidden) return answer("still");

  // Everything around the target, through shadow roots and same-origin frames, and the roots that hold animations.
  var around = new Set();
  var roots = new Set();
  for (var at = el; at; ) {
    around.add(at);
    roots.add(at.getRootNode());
    roots.add(at.ownerDocument);
    var win = at.ownerDocument.defaultView;
    at = up(at) || (win && win !== window ? win.frameElement : null);
  }
  // Names in getKeyframes() that are no property, and properties that only repaint.
  var STAYS = /^(?:offset|computedOffset|easing|composite|opacity|visibility|filter|backdropFilter|fill|cursor|clipPath|zIndex|pointerEvents|color|.*Color|.*Shadow|(?:background|mask|stroke|outline|textDecoration).*)$/;
  var CARRIES = /^(?:transform|translate|rotate|scale|perspective|cssOffset|offset[A-Z].*)$/;
  // What moves the target now: finite when it will come to an end, layout when something elsewhere takes space.
  function movers() {
    var found = { any: false, finite: false, layout: false };
    roots.forEach(function (root) {
      root.getAnimations().forEach(function (animation) {
        var effect = animation.effect;
        if (animation.playState !== "running" || !animation.playbackRate || !effect || !effect.target) return;
        if (Object.prototype.toString.call(animation.timeline) !== "[object DocumentTimeline]") return;
        var names = effect.getKeyframes().flatMap(Object.keys).filter(function (name) {
          return !STAYS.test(name);
        });
        var takesSpace = names.some(function (name) {
          return !CARRIES.test(name);
        });
        var timing = effect.getComputedTiming();
        if (names.length && around.has(effect.target) && !effect.pseudoElement) {
          found.any = true;
          if (timing.endTime !== Infinity && timing.progress !== null) found.finite = true;
        } else if (takesSpace) {
          found.any = found.layout = true;
        }
      });
    });
    return found;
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
    return { at: performance.now(), left: x, top: y, right: x + box.width, bottom: y + box.height };
  }
  function nextFrame() {
    return new Promise(function (resolve) {
      requestAnimationFrame(resolve);
      setTimeout(resolve, 100);
    });
  }
  // A click at the centre would have hit the target all through the last three frames and at least 40 ms.
  function holdsStill(boxes) {
    var now = boxes[boxes.length - 1];
    var x = (now.left + now.right) / 2;
    var y = (now.top + now.bottom) / 2;
    return boxes.length > 2 && now.at - boxes[0].at >= 40 && boxes.every(function (box) {
      return x >= box.left && x <= box.right && y >= box.top && y <= box.bottom;
    });
  }
  async function settle() {
    var from = reg.settledAt;
    var now = boxNow();
    if (args.last && from && from.el.deref() === el && (from.box.left !== now.left || from.box.top !== now.top)) {
      // It was scrolled. What a page starts then runs from the second frame on.
      await nextFrame();
      await nextFrame();
    }
    if (!movers().any) return "still";
    var until = performance.now() + args.waitMs;
    for (var boxes = []; ; await nextFrame()) {
      now = boxNow();
      boxes.push(now);
      while (boxes.length > 3 && now.at - boxes[1].at >= 40) boxes.shift();
      var holds = holdsStill(boxes);
      var moving = movers();
      var unmoved = boxes.every(function (box) {
        return box.left === now.left && box.top === now.top;
      });
      if (!moving.any || (holds && !moving.finite && (unmoved || !moving.layout))) return "settled";
      if (performance.now() >= until) return holds ? "settled" : "moving";
    }
  }
  var state = await settle();
  reg.settledAt = { el: new WeakRef(el), box: boxNow() };
  return answer(state);
})
