(async function (args, node) {
  // Waits while an animation is about to carry an input's target away from the point where it is now. Answers null when
  // the target is gone, else "still", "moving" when that did not end within waitMs, or "changed": with pinned, the words
  // of the page must be the same after a wait. node is the element for a closed shadow root, else args.backendNodeId
  // names it.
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
  var roots = new Set([document]);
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

  // Tells later whether words, labels or values of the page went and others came. What only came or only went is a page
  // that loads, and a clock may tick.
  function watchWords() {
    var TIME = /\b(\d{1,2}):(\d\d):(\d\d)\b/g;
    var gone = false;
    var come = false;
    function secondsIn(text) {
      return Array.from(text.matchAll(TIME), function (time) { return time[1] * 3600 + time[2] * 60 + Number(time[3]); });
    }
    function compare(was, is) {
      was = (was || "").trim();
      is = (is || "").trim();
      var times = secondsIn(is);
      var isTick = was.replace(TIME, "") === is.replace(TIME, "") &&
        secondsIn(was).every(function (time, i) { return Math.abs(time - times[i]) <= 5; });
      if (isTick) return;
      gone = gone || Boolean(was);
      come = come || Boolean(is);
    }
    function wordsIn(nodes) {
      return Array.from(nodes, function (one) {
        var fields = one.nodeType === 1 ? [one].concat(Array.from(one.querySelectorAll("img,input,textarea,select"))) : [];
        return one.textContent + fields.map(function (at) { return at.alt || at.value || at.src || ""; }).join(" ");
      }).join(" ");
    }
    function read(changes) {
      changes.forEach(function (change) {
        if (change.type === "attributes") compare(change.oldValue, change.target.getAttribute(change.attributeName));
        else if (change.type === "characterData") compare(change.oldValue, change.target.data);
        else compare(wordsIn(change.removedNodes), wordsIn(change.addedNodes));
      });
    }
    var observer = new MutationObserver(read);
    var values = new Map();
    // A set also visits what is added on the way: the open shadow roots and frames inside.
    roots.forEach(function (root) {
      observer.observe(root, {
        subtree: true, childList: true, characterDataOldValue: true, attributeOldValue: true,
        attributeFilter: ["alt", "aria-label", "href", "placeholder", "src", "title", "value"],
      });
      root.querySelectorAll("*").forEach(function (one) {
        if (one.shadowRoot instanceof ShadowRoot) roots.add(one.shadowRoot);
        if (one.tagName === "IFRAME" && one.contentDocument) roots.add(one.contentDocument);
        if (/^(?:INPUT|TEXTAREA|SELECT)$/.test(one.tagName)) values.set(one, one.value);
      });
    });
    return {
      haveChanged: function () {
        read(observer.takeRecords());
        values.forEach(function (value, field) { compare(value, field.value); });
        return gone && come;
      },
      end: function () { observer.disconnect(); },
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
    return { x: x + box.width / 2, y: y + box.height / 2, w: box.width, h: box.height };
  }
  function nextFrame() {
    return new Promise(function (resolve) {
      requestAnimationFrame(resolve);
      setTimeout(resolve, 100);
    });
  }
  // Whether a click at the middle would hit the target all through the next milliseconds. The animations are set ahead
  // and back before anything is drawn. A link around floating content has no size.
  function stays(moving, milliseconds) {
    var now = boxNow();
    var was = moving.map(function (animation) { return [animation.startTime, animation.currentTime]; });
    try {
      for (var ahead = 10; ahead <= milliseconds; ahead += 10) {
        moving.forEach(function (animation, i) {
          var end = animation.effect.getComputedTiming().endTime;
          var to = was[i][1] + ahead * animation.playbackRate;
          // At its end it would finish.
          animation.currentTime = Math.max(Math.min(to, end - 0.01), Math.min(was[i][1], 0.01));
        });
        var then = boxNow();
        if (Math.abs(then.x - now.x) > Math.max(Math.min(now.w, then.w) * 0.4, 8)) return false;
        if (Math.abs(then.y - now.y) > Math.max(Math.min(now.h, then.h) * 0.4, 8)) return false;
      }
      return true;
    } finally {
      moving.forEach(function (animation, i) {
        if (was[i][0] === null) animation.currentTime = was[i][1];
        else animation.startTime = was[i][0];
      });
    }
  }

  var began = performance.now();
  var until = began + args.waitMs;
  // Whether an animation ends in time, so that waiting for it helps.
  function endsInTime(animation) {
    var left = (animation.effect.getComputedTiming().endTime - animation.currentTime) / Math.abs(animation.playbackRate);
    return performance.now() + left <= until;
  }
  var words = null;
  try {
    // A hidden page draws no frames, so nothing on it moves.
    while (!document.hidden) {
      var moving = carriers().filter(function (animation) {
        // A frame out of view begins none.
        return animation.currentTime !== null && !(animation.pending && performance.now() - began > 250);
      });
      // The mouse is pressed some frames from now. A target that goes on for ever is hit as well as it can be.
      var isOver = performance.now() >= until;
      if (!moving.length || stays(moving, !isOver && moving.some(endsInTime) ? 100 : 20)) break;
      if (isOver) return "moving";
      if (args.pinned && !words) words = watchWords();
      await nextFrame();
      if (isGone()) return null;
    }
    return words && words.haveChanged() ? "changed" : "still";
  } finally {
    if (words) words.end();
  }
})
