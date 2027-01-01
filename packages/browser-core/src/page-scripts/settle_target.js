(async function (args, node) {
  // Waits while an animation is about to carry an input's target away from the point where it is now. Answers null when
  // the target is gone, else "still", "moving" when that did not end within waitMs, or "turned" when the
  // page turned on or off what the click acts on, or "changed": after a wait the words
  // of the page must be the same with pinned "page", those of the target alone with "name". node is the element for a
  // closed shadow root, else args.backendNodeId names it.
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
  for (var at = el; at; ) {
    around.push(at);
    var root = Node.prototype.getRootNode.call(at);
    var win = at.ownerDocument.defaultView;
    at = slotOf(at) || parentOf(at) || (root.nodeType === 11 && root.host) || (win && win !== window ? win.frameElement : null);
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

  var getAttribute = Element.prototype.getAttribute;
  var shadowOf = native(Element.prototype, "shadowRoot");
  var typeOf = native(Node.prototype, "nodeType");
  var nameOf = native(Node.prototype, "nodeName");
  var childrenOf = native(Node.prototype, "childNodes");
  // The title of a drawing names it, unlike that of the document.
  function isUnseen(node) {
    return nameOf(node) === "TITLE" || /^(?:SCRIPT|STYLE|LINK|META|NOSCRIPT|TEMPLATE)$/i.test(nameOf(node));
  }
  var LABELS = ["alt", "aria-label", "href", "placeholder", "title"];
  // What each element says itself, in order, through open shadow roots and frames of the same origin. holder is what is
  // around root.
  function readWords(root, holder, words) {
    var walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, function (node) {
      return isUnseen(node) ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT;
    });
    for (var node = root; node; node = walker.nextNode()) {
      var parent = parentOf(node) || holder;
      if (typeOf(node) === 3 && words.has(parent)) words.get(parent).said += node.data;
      if (typeOf(node) !== 1) continue;
      var labels = LABELS.map(function (name) { return getAttribute.call(node, name) || ""; });
      var value = /^(?:INPUT|TEXTAREA|SELECT)$/.test(nameOf(node)) ? node.value : "";
      // A picture that is still to load often has its data in place of an address.
      var source = nameOf(node) === "IMG" && getAttribute.call(node, "src") || "";
      words.set(node, { parent: parent, said: labels.concat(value, "").join(" "), source: source.startsWith("data:") ? "" : source });
      if (shadowOf(node)) readWords(shadowOf(node), node, words);
      if (nameOf(node) === "IFRAME" && node.contentDocument) readWords(node.contentDocument, node, words);
    }
  }
  function wordsNow() {
    var words = new Map();
    readWords(document, null, words);
    // A closed shadow root around the target is reached from the inside only.
    around.forEach(function (one) {
      var root = Node.prototype.getRootNode.call(one);
      if (!words.has(one)) readWords(root, root.host || null, words);
    });
    words.forEach(function (one) { one.said = one.said.replace(/\s+/g, " ").trim(); });
    return words;
  }
  // What a control is called, which is what a role selector names: its label, its text through slots, or its title.
  function nameFrom(node) {
    if (typeOf(node) === 3) return node.data;
    if (typeOf(node) !== 1 || isUnseen(node)) return "";
    var label = getAttribute.call(node, "aria-label") || getAttribute.call(node, "alt");
    if (label) return label;
    if (nameOf(node) === "INPUT" && /^(?:button|submit|reset)$/.test(node.type)) return node.value;
    var inside = nameOf(node) === "SLOT" ? node.assignedNodes({ flatten: true }) : childrenOf(shadowOf(node) || node);
    var text = Array.from(inside, nameFrom).join("");
    return text.trim() ? text : getAttribute.call(node, "title") || getAttribute.call(node, "placeholder") || "";
  }
  function nameNow() {
    var root = Node.prototype.getRootNode.call(el);
    var labels = (getAttribute.call(el, "aria-labelledby") || "").split(/\s+/).map(function (id) { return id && root.getElementById(id); });
    return [el].concat(labels, Array.from(el.labels || [])).filter(Boolean).map(nameFrom).join("\n").replace(/\s+/g, " ").trim();
  }
  // Whether what the click acts on is on or open. A click that waited must not turn back what the page did meanwhile.
  function stateNow() {
    var STATES = ["aria-checked", "aria-pressed", "aria-expanded"];
    var at = around.find(function (one) {
      return /^(?:LABEL|SUMMARY|INPUT)$/.test(nameOf(one)) || STATES.some(function (name) { return getAttribute.call(one, name); });
    });
    if (!at) return "";
    if (nameOf(at) === "SUMMARY") return String(parentOf(at) && parentOf(at).open);
    at = (nameOf(at) === "LABEL" && at.control) || at;
    var states = STATES.map(function (name) { return getAttribute.call(at, name) || "false"; });
    return states.concat(nameOf(at) === "INPUT" && [at.checked, at.indeterminate]).join();
  }
  var TIME = /\b(\d{1,2}):(\d\d):(\d\d)\b/g;
  function secondsIn(text) {
    return Array.from(text.matchAll(TIME), function (time) { return time[1] * 3600 + time[2] * 60 + Number(time[3]); });
  }
  // Whether only times went on, and by no more than what passed.
  function isTick(was, is) {
    var times = secondsIn(is);
    var passed = (performance.now() - began) / 1000 + 1.5;
    return was.replace(TIME, "") === is.replace(TIME, "") &&
      secondsIn(was).every(function (time, i) { return Math.abs(time - times[i]) <= passed; });
  }
  // Whether few are all in many, in the same order.
  function isWithin(few, many) {
    var found = 0;
    many.forEach(function (one) { if (found < few.length && few[found] === one) found += 1; });
    return found === few.length;
  }
  // Whether words of the page gave way to others in the same place. What only came or only went there is a page that loads.
  function gaveWay(before) {
    var after = wordsNow();
    var places = new Map();
    // Elements that came or went belong to the innermost one around them that stayed.
    function placeOf(node, words) {
      while (node && !(before.has(node) && after.has(node))) node = words.has(node) ? words.get(node).parent : null;
      if (!places.has(node)) places.set(node, { lost: [], got: [] });
      return places.get(node);
    }
    var ticks = [];
    var isReplaced = false;
    before.forEach(function (was, node) {
      var is = after.get(node);
      var stayed = is && is.parent === was.parent;
      if (stayed && was.source && is.source && is.source !== was.source) isReplaced = true;
      var said = stayed ? was.said : (was.said + " " + was.source).trim();
      if (!said || (stayed && is.said === was.said)) return;
      if (!stayed || !is.said) {
        placeOf(was.parent, before).lost.push(said);
        if (stayed) placeOf(node, before).lost.push(said);
      } else if (isTick(was.said, is.said) && !Node.prototype.contains.call(el, node)) ticks.push(node);
      else isReplaced = true;
    });
    after.forEach(function (is, node) {
      var was = before.get(node);
      var stayed = was && is.parent === was.parent;
      var said = stayed ? is.said : (is.said + " " + is.source).trim();
      if (!said || (stayed && was.said)) return;
      placeOf(is.parent, after).got.push(said);
      if (stayed) placeOf(node, after).got.push(said);
    });
    // The one clock of the page may tick. Entries of a log say the same words with other times.
    after.forEach(function (is, node) {
      if (ticks.length && node !== ticks[0] && is.said.replace(TIME, "") === after.get(ticks[0]).said.replace(TIME, "") && secondsIn(is.said).length) isReplaced = true;
    });
    places.forEach(function (place) {
      isReplaced = isReplaced || !(isWithin(place.lost, place.got) || isWithin(place.got, place.lost));
    });
    return isReplaced || ticks.length > 1;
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
          var to = was[i][1] + ahead * animation.playbackRate;
          // A transition that was seen at its end counts as over, and the next one of the page would not run.
          var isTransition = Object.prototype.toString.call(animation) === "[object CSSTransition]";
          animation.currentTime = isTransition ? Math.min(to, Math.max(was[i][1], animation.effect.getComputedTiming().endTime - 1)) : to;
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
  var state = null;
  var home = parentOf(el);
  // When the animations that are there at first end, and since when others have been waiting to begin.
  var endOf = null;
  var pendingSince = new WeakMap();
  // A page may start the next move some frames after the last one, so after a wait the target has to stay for a while.
  var waited = false;
  var hasNext = false;
  var calmSince = null;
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
    hasNext = hasNext || moving.some(function (animation) { return timeLeft(animation) < Infinity; });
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
      // One that never ends has no next move, unless another one ran with it.
      var isEndless = moving.length > 0 && moving.every(function (animation) { return timeLeft(animation) === Infinity; });
      if (!waited || (isEndless && !hasNext) || now - calmSince >= 100) break;
    } else {
      calmSince = null;
      waited = true;
      if (isOver && !(endsNow && now < until + 200)) return "moving";
    }
    if (state === null) state = stateNow();
    if (args.pinned && !words) words = args.pinned === "page" ? wordsNow() : { name: nameNow() };
    await nextFrame();
    if (isGone()) return null;
  }
  if (words && parentOf(el) !== home) return "changed";
  if (words && (args.pinned === "page" ? gaveWay(words) : words.name !== nameNow())) return "changed";
  return state !== null && state !== stateNow() ? "turned" : "still";
})
