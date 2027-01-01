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
  var STAYS = /^(?:offset|computedOffset|easing|composite|opacity|visibility|filter|backdropFilter|fill|cursor|clipPath|zIndex|pointerEvents|color|.*Color|.*Shadow|(?:background|mask|stroke|outline|textDecoration).*|border.*Radius)$/;
  function carriers() {
    return around.flatMap(function (one) {
      return Element.prototype.getAnimations.call(one).filter(function (animation) {
        if (animation.playState !== "running" || !animation.playbackRate || !animation.effect) return false;
        if (Object.prototype.toString.call(animation.timeline) !== "[object DocumentTimeline]") return false;
        return animation.effect.getKeyframes().flatMap(Object.keys).some(function (name) { return !STAYS.test(name); });
      });
    });
  }

  function holds(outer, inner) {
    return Node.prototype.contains.call(outer, inner);
  }
  var TIME = /\b(?:(\d{1,2}):)?(\d{1,2}):(\d\d)\b/g;
  var LABELS = ["alt", "aria-label", "href", "placeholder", "title"];
  var UNSEEN = /^(?:SCRIPT|STYLE|LINK|META|TITLE|NOSCRIPT|TEMPLATE)$/;
  function secondsIn(text) {
    return Array.from(text.matchAll(TIME), function (time) { return (time[1] || 0) * 3600 + time[2] * 60 + Number(time[3]); });
  }
  // Whether only times went on, and by no more than what passed.
  function isTick(was, is) {
    var times = secondsIn(is);
    var passed = (performance.now() - began) / 1000 + 1.5;
    return was.replace(TIME, "") === is.replace(TIME, "") &&
      secondsIn(was).every(function (time, i) { return Math.abs(time - times[i]) <= passed; });
  }
  function wordsIn(node) {
    if (node && node.nodeType === 3) return node.data;
    if (!node || node.nodeType !== 1 || UNSEEN.test(node.tagName)) return "";
    var inside = node.shadowRoot && node.shadowRoot.nodeType === 11 ? Array.from(node.shadowRoot.childNodes, wordsIn) : [];
    var labels = LABELS.map(function (name) { return node.getAttribute(name) || ""; });
    var value = /^(?:INPUT|SELECT)$/.test(node.tagName) ? String(node.value) : "";
    return inside.concat(Array.from(node.childNodes, wordsIn), labels, value).join(" ");
  }
  // Whether words went and others came, from what nodes said and where they were at first.
  function gaveWay(said, parents, frames) {
    var gone = false;
    var come = false;
    function isNew(node) {
      for (; node; node = node.parentNode) if (parents.has(node) && !parents.get(node).at) return true;
      return false;
    }
    function compare(was, is, at) {
      was = (was || "").replace(/\s+/g, " ").trim();
      is = (is || "").replace(/\s+/g, " ").trim();
      // A longer text that goes on is one that is still being written.
      if (was === is || (!holds(el, at) && isTick(was, is)) || (was.length >= 20 && is.startsWith(was))) return;
      gone = gone || Boolean(was);
      come = come || Boolean(is);
    }
    said.forEach(function (names, node) {
      if (!node.isConnected || isNew(node)) return;
      Object.keys(names).forEach(function (name) {
        compare(names[name], name === "data" ? node.data : name === "now" ? node.value : node.getAttribute(name), node);
      });
    });
    var lost = new Map();
    var got = new Map();
    parents.forEach(function (from, node) {
      var to = node.isConnected ? node.parentNode : null;
      if (isNew(from.at)) return;
      if (from.at === to) return to && compare(from.words, wordsIn(node), to);
      if (from.at) lost.set(from.at, (lost.get(from.at) || "") + " " + from.words);
      if (to && !isNew(to)) got.set(to, (got.get(to) || []).concat(node));
    });
    new Set(Array.from(lost.keys()).concat(Array.from(got.keys()))).forEach(function (at) {
      var nodes = (got.get(at) || []).sort(function (one, other) { return one.compareDocumentPosition(other) & 4 ? -1 : 1; });
      compare(lost.get(at), nodes.map(wordsIn).join(" "), at);
    });
    frames.forEach(function (was, frame) {
      var is = frame.isConnected && frame.contentDocument;
      if (is && is !== was.at) compare(was.words, wordsIn(is.documentElement), frame);
    });
    return gone && come;
  }
  // Tells later whether words, labels or values of the page went and others came, from what was there at first to what
  // is there then. What only came or only went is a page that loads, and a clock may tick.
  function watchWords() {
    // What nodes said at first, and the parents and words that those had which came, went or moved. One that came had none.
    var said = new Map();
    var parents = new Map();
    var frames = new Map();
    function keep(node, name, was) {
      if (!said.has(node)) said.set(node, {});
      if (!(name in said.get(node))) said.get(node)[name] = was;
    }
    function read(changes) {
      changes.forEach(function (change) {
        var at = change.target;
        if (at.nodeType === 8 || UNSEEN.test((at.nodeType === 1 ? at : parentOf(at) || at).tagName)) return;
        change.removedNodes.forEach(function (node) { if (!parents.has(node)) parents.set(node, { at: at, words: wordsIn(node) }); });
        change.addedNodes.forEach(function (node) { if (!parents.has(node)) parents.set(node, { at: null, words: "" }); });
        if (change.type === "characterData") keep(at, "data", change.oldValue);
        // A progress bar has a value too.
        if (change.type === "attributes" && (change.attributeName !== "value" || at.tagName === "INPUT")) keep(at, change.attributeName, change.oldValue);
      });
    }
    var observer = new MutationObserver(read);
    // A set also visits what is added on the way: the open shadow roots and frames inside.
    roots.forEach(function (root) {
      observer.observe(root, {
        subtree: true, childList: true, characterDataOldValue: true, attributeOldValue: true,
        attributeFilter: LABELS.concat("value"),
      });
      root.querySelectorAll("*").forEach(function (one) {
        if (one.shadowRoot && one.shadowRoot.nodeType === 11) roots.add(one.shadowRoot);
        if (one.tagName === "IFRAME" && one.contentDocument) {
          roots.add(one.contentDocument);
          frames.set(one, { at: one.contentDocument, words: wordsIn(one.contentDocument.documentElement) });
        }
        if (/^(?:INPUT|TEXTAREA|SELECT)$/.test(one.tagName)) keep(one, "now", one.value);
      });
    });
    return {
      haveChanged: function () {
        read(observer.takeRecords());
        return gaveWay(said, parents, frames);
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
    // Setting the time would end a change of its rate that is under way.
    if (moving.some(function (animation) { return animation.pending && animation.startTime !== null; })) return false;
    var now = boxNow();
    var was = moving.map(function (animation) { return [animation.startTime, animation.currentTime]; });
    try {
      for (var ahead = 10; ahead <= milliseconds; ahead += 10) {
        moving.forEach(function (animation, i) {
          animation.currentTime = was[i][1] + ahead * animation.playbackRate;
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
  function timeLeft(animation) {
    var to = animation.playbackRate > 0 ? animation.effect.getComputedTiming().endTime : 0;
    return (to - animation.currentTime) / animation.playbackRate;
  }
  var words = null;
  // When the animations that are there at first end, and since when others have been waiting to begin.
  var endOf = null;
  var pendingSince = new WeakMap();
  // A page may start the next move some frames after the last one, so after a wait the target has to stay for a while.
  var waited = false;
  var calmSince = null;
  try {
    // A hidden page draws no frames, so nothing on it moves.
    while (!document.hidden) {
      var moving = carriers().filter(function (animation) {
        if (!pendingSince.has(animation)) pendingSince.set(animation, performance.now());
        // A frame out of view begins none.
        return animation.currentTime !== null && !(animation.pending && performance.now() - pendingSince.get(animation) > 250);
      });
      var now = performance.now();
      endOf = endOf || new Map(moving.map(function (animation) { return [animation, now + timeLeft(animation)]; }));
      // Waiting helps for those that are there at first and end soon. A page may start others, or the same again, for ever.
      var ending = moving.filter(function (animation) { return now <= endOf.get(animation) + 50; });
      var isOver = now >= until;
      var helps = !isOver && ending.some(function (animation) { return endOf.get(animation) <= began + Math.min(args.waitMs, 3000); });
      // The mouse is pressed some frames from now. A target that goes on for ever is hit as well as it can be.
      var ahead = helps ? 100 : 20;
      // Where an animation ends, its target may be somewhere else at once.
      var endsNow = ending.some(function (animation) { return timeLeft(animation) <= ahead; });
      // A target beside the window comes in by itself, unless it is in something that scrolls sideways.
      var middle = boxNow().x;
      var isAside = helps && (middle < 0 || middle > window.innerWidth) && !around.some(function (one) {
        return one !== one.ownerDocument.documentElement && one.scrollWidth > one.clientWidth && /auto|scroll/.test(getComputedStyle(one).overflowX);
      });
      if (!moving.length || (!endsNow && !isAside && stays(moving, ahead))) {
        if (calmSince === null) calmSince = now;
        if (!waited || now - calmSince >= 100) break;
      } else {
        calmSince = null;
        waited = true;
        if (isOver && !(endsNow && now < until + 200)) return "moving";
      }
      if (args.pinned && !words) words = watchWords();
      await nextFrame();
      if (isGone()) return null;
    }
    return words && words.haveChanged() ? "changed" : "still";
  } finally {
    if (words) words.end();
  }
})
