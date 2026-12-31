(function(opts) {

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

  // The time before and after when nothing else in a short text changed.
  function tickOf(was, is) {
    var TIME = /^(.*?)(?<![\d:])(\d{1,2}):([0-5]\d):([0-5]\d)(?![\d:])(.*)$/s;
    var from = was.length <= 200 && TIME.exec(was);
    var to = is.length <= 200 && TIME.exec(is);
    if (!from || !to || from[1] !== to[1] || from[5] !== to[5]) return null;
    return [from, to].map(function (time) { return time[2] * 3600 + time[3] * 60 + Number(time[4]); });
  }
  // Whether the document shows one time only. A log shows one in each entry, and there another time is another entry.
  var isOnlyTime = null;
  function showsOneTime() {
    function timesIn(node) { return (node.textContent.match(/\d:[0-5]\d:[0-5]\d/g) || []).length; }
    if (isOnlyTime === null) {
      var unseen = Array.from(document.querySelectorAll("script,style"));
      isOnlyTime = unseen.reduce(function (left, node) { return left - timesIn(node); }, timesIn(document.documentElement)) === 1;
    }
    return isOnlyTime;
  }
  // Whether a text belongs to something to click or to one of many rows.
  var ITEMS = "a,button,label,summary,select,textarea,li,tr,article,[tabindex]:not([tabindex^='-']),[onclick],[contenteditable]," +
    ["article", "button", "checkbox", "combobox", "gridcell", "link", "listitem", "menuitem", "menuitemcheckbox",
      "menuitemradio", "option", "radio", "row", "switch", "tab", "treeitem"]
      .map(function (role) { return '[role="' + role + '"]'; }).join();
  function isInItem(el) {
    if (getComputedStyle(el).cursor === "pointer") return true;
    for (; el; el = assignedSlotOf(el) || parentElementOf(el) || rootNodeOf(el).host) if (matches(el, ITEMS)) return true;
    return false;
  }
  // Whether a change is a tick of the one clock of the document, which goes with the time that passes.
  function isClock(change) {
    var gone = change.removedNodes;
    var come = change.addedNodes;
    var isText = change.type === "characterData";
    if (!isText && !(gone.length === 1 && come.length === 1 && gone[0].nodeType === 3 && come[0].nodeType === 3)) return false;
    var tick = isText ? tickOf(change.oldValue, change.target.data) : tickOf(gone[0].data, come[0].data);
    var el = isText ? change.target.parentElement : change.target;
    if (!tick || !el) return false;
    var way = Math.sign(tick[1] - tick[0]);
    var now = performance.now() / 1000;
    var clock = reg.clock;
    var isKnown = Boolean(clock.el) && clock.el.deref() === el;
    // A clock never pauses, unlike the time of the latest event, and stays in its element.
    var isRunning = now - clock.last <= 2.5 && (isKnown || !clock.el);
    // The times in a shadow root or a frame are not in the text of the document.
    if (!(isKnown && way === 0) && (!document.contains(el) || isInItem(el) || !showsOneTime())) return false;
    // The same second drawn again.
    if (way === 0) return isRunning && clock.unsure <= 0;
    if (!clock.way) Object.assign(clock, { way: way, start: tick[0], at: now, el: new WeakRef(el) });
    // It goes one way, unlike a timer that starts again, and keeps up with the time that passes.
    var goesOn = isRunning && way === clock.way && Math.abs((tick[1] - clock.start) * way - (now - clock.at)) <= 2;
    if (!goesOn) reg.clock = { last: now, unsure: 2 };
    if (!goesOn) return false;
    clock.last = now;
    // After a break two events in a row are no clock yet.
    clock.unsure -= 1;
    return clock.unsure < 0;
  }
  // The isolated registry lives for one document. Count even a change that
  // is undone between reads, without keeping detached documents alive.
  if (!reg.mutations) {
    reg.generation = 0;
    reg.clock = { last: performance.now() / 1000, unsure: 0 };
    reg.fields = new WeakMap();
    reg.unseen = 0;
    reg.mutations = new MutationObserver(function (changes) {
      isOnlyTime = null;
      // Counted first, so that a change still counts when the check fails.
      reg.generation += 1;
      if (!changes.every(isClock)) return;
      reg.generation -= 1;
      reg.hasTicked = true;
    });
    reg.watched = new WeakSet();
  }
  var roots = new Set();
  function watch(root) {
    roots.add(root);
    if (reg.watched.has(root)) return;
    reg.mutations.observe(root, { subtree: true, childList: true, attributes: true, characterDataOldValue: true });
    reg.watched.add(root);
  }
  // What a script sets in a field, and a frame that loads again, change no node that is watched. The ticks of a clock
  // used to cover for that, so the host counts them on a tab where one was left out.
  function countUnseenChanges() {
    var hasNew = false;
    roots.forEach(function (root) {
      var state = 7;
      root.querySelectorAll("input,textarea,option").forEach(function (field) {
        var said = field.value + (field.checked || field.selected ? "\n+" : "\n");
        for (var i = 0; i < said.length; i += 1) state = Math.imul(state ^ said.charCodeAt(i), 16777619);
      });
      if (reg.fields.has(root) ? reg.fields.get(root) !== state : reg.isRead) hasNew = true;
      reg.fields.set(root, state);
    });
    // The observer lives on with this scope and would keep them alive.
    roots.clear();
    reg.isRead = true;
    if (hasNew) reg.unseen += 1;
  }
  function trackDocument(doc) {
    watch(doc);
    if (tracker && typeof tracker.ensureDocument === "function") {
      try { tracker.ensureDocument(doc); } catch (_) {}
    }
  }
  trackDocument(document);


  // Hit tests one walk may spend on finding covered elements. Past it, elements are left unmarked.
  var hitTestsLeft = 2048;
  function hasBackground(style) {
    if (style.backgroundImage && style.backgroundImage !== "none") return true;
    var color = style.backgroundColor || "";
    if (color === "" || color === "transparent") return false;
    var alpha = /^rgba\(/.test(color) || color.indexOf("/") !== -1 ? /([\d.]+)%?\s*\)$/.exec(color) : null;
    return !alpha || parseFloat(alpha[1]) > 0;
  }
  // A layer drawn over the page. A transparent one takes the click but hides nothing.
  function isPaintedLayer(el, style) {
    var tag = tagOf(el);
    if (tag === "DIALOG" || tag === "IFRAME") return true;
    var positioned = style.position === "fixed" || style.position === "absolute" || style.position === "sticky";
    return positioned && (hasBackground(style) || attributeOf(el, "aria-modal") === "true");
  }
  // Whether what is on top at a point of the frame's viewport hides the target there.
  function isCoveredIn(at, target, x, y) {
    var hit = at.doc.elementFromPoint(x, y);
    for (var depth = 0; hit && shadowRootOf(hit) && depth < 32; depth += 1) {
      var inside = shadowRootOf(hit).elementFromPoint(x, y);
      if (!inside || inside === hit) break;
      hit = inside;
    }
    var around = new Set();
    for (var up = target; up; up = flatParent(up)) around.add(up);
    var painted = false;
    for (var node = hit; node && !around.has(node); node = flatParent(node)) {
      if (nodeTypeOf(node) !== 1) continue;
      if (tagOf(node) === "LABEL" && node.control === target) return false;
      var style = at.win.getComputedStyle(node);
      painted = !isTransparent(style) && (painted || isPaintedLayer(node, style));
    }
    return Boolean(node) && node !== target && painted;
  }
  // Whether painted layers hide every sampled point of the part of el that is in view, in its own document and in the
  // documents around its frame.
  function isOccluded(el, rect, style) {
    if (style.pointerEvents === "none" || isTransparent(style) || closestOf(el, "[inert]")) return false;
    var left = Math.max(frame.x + rect.left * frame.scaleX, frame.clip.left);
    var top = Math.max(frame.y + rect.top * frame.scaleY, frame.clip.top);
    var right = Math.min(frame.x + rect.right * frame.scaleX, frame.clip.right);
    var bottom = Math.min(frame.y + rect.bottom * frame.scaleY, frame.clip.bottom);
    if (!(right - left >= 2 && bottom - top >= 2)) return false;
    var points = [
      [(left + right) / 2, (top + bottom) / 2],
      [left + 1, top + 1], [right - 1, top + 1], [left + 1, bottom - 1], [right - 1, bottom - 1]
    ];
    return points.every(function (point) {
      var target = el;
      for (var at = frame; at; at = at.outer) {
        if (hitTestsLeft <= 0) return false;
        hitTestsLeft -= 1;
        if (isCoveredIn(at, target, (point[0] - at.x) / at.scaleX, (point[1] - at.y) / at.scaleY)) return true;
        target = at.host;
      }
      return false;
    });
  }

  var maxElements = opts.maxElements || 4096;
  // A query is not looked at here (ops.rs filter_observation_by_query): a secret split over elements is only
  // recognised while all of them are there, and matching raw text would tell whether a hidden value holds the guess.
  function numberOpt(value, fallback) {
    return typeof value === "number" && isFinite(value) ? value : fallback;
  }
  var rootFrameId = (opts && typeof opts.frameId === "string" && opts.frameId) ? opts.frameId : "main";
  var MAX_FRAME_DEPTH = 5;
  // The document being walked and where its viewport sits in the tab's viewport: a point p of the
  // document is at (x + p.x * scaleX, y + p.y * scaleY) and shows only inside clip.
  frame = {
    id: rootFrameId,
    doc: document,
    win: window,
    x: numberOpt(opts.offsetX, 0),
    y: numberOpt(opts.offsetY, 0),
    scaleX: numberOpt(opts.scale, 1),
    scaleY: numberOpt(opts.scale, 1),
    clip: opts.clip || { left: 0, top: 0, right: window.innerWidth || 0, bottom: window.innerHeight || 0 },
    // The document around this one and the iframe element that shows it there.
    outer: null,
    host: null,
    depth: 0
  };
  function tabBounds(rect) {
    return {
      x: Math.round(frame.x + rect.left * frame.scaleX),
      y: Math.round(frame.y + rect.top * frame.scaleY),
      width: Math.round(rect.width * frame.scaleX),
      height: Math.round(rect.height * frame.scaleY)
    };
  }
  // The frame inside a same-origin <iframe> element, or null when none of its document can show.
  function innerFrame(el, style, id, doc, win) {
    var rect = boxOf(el);
    if (!el.offsetWidth || !el.offsetHeight) return null;
    var scaleX = rect.width / el.offsetWidth;
    var scaleY = rect.height / el.offsetHeight;
    var padLeft = parseFloat(style.paddingLeft) || 0;
    var padTop = parseFloat(style.paddingTop) || 0;
    var x = frame.x + (rect.left + (el.clientLeft + padLeft) * scaleX) * frame.scaleX;
    var y = frame.y + (rect.top + (el.clientTop + padTop) * scaleY) * frame.scaleY;
    scaleX *= frame.scaleX;
    scaleY *= frame.scaleY;
    var width = (el.clientWidth - padLeft - (parseFloat(style.paddingRight) || 0)) * scaleX;
    var height = (el.clientHeight - padTop - (parseFloat(style.paddingBottom) || 0)) * scaleY;
    if (!(width >= 1 && height >= 1)) return null;
    return {
      id: id,
      doc: doc,
      win: win,
      x: x,
      y: y,
      scaleX: scaleX,
      scaleY: scaleY,
      clip: {
        left: Math.max(frame.clip.left, x),
        top: Math.max(frame.clip.top, y),
        right: Math.min(frame.clip.right, x + width),
        bottom: Math.min(frame.clip.bottom, y + height)
      },
      outer: frame,
      host: el,
      depth: frame.depth + 1
    };
  }
  var skipInlineIframes = Boolean(opts && opts.skipInlineIframes);
  var elements = [];
  var omittedCap = 0;
  var unsaid = [];
  // Whether the walk is in the title of a picture.
  var inTitle = false;
  var parentIds = new WeakMap();
  // The name each delivered element has, by its id.
  var namesById = new Map();
  // Buttons and links that show a hand, and what is in them.
  var pointerElements = new WeakSet();
  var frames = [{ frameId: rootFrameId, parentFrameId: null, url: location.href }];
  var frameIndex = 1;
  // Frame ids inside a child-frame walk carry that frame's id, so they never repeat the tab's own.
  var framePrefix = rootFrameId === "main" ? "" : rootFrameId + "/";
  // The last two are Chrome's own PDF viewer.
  var isPdf =
    (typeof document.contentType === "string" && /^application\/(?:x-)?pdf(?:\s*;|$)/i.test(document.contentType.trim())) ||
    Boolean(document.querySelector('embed[type^="application/pdf" i], object[type^="application/pdf" i], embed[type^="application/x-pdf" i], object[type^="application/x-pdf" i], embed[type="application/x-google-chrome-pdf" i], iframe[src^="chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/"]'));

  var root = document.body || document.documentElement;
  if (root) {
    var visitedNodes = new WeakSet();
    var MAX_COMPOSED_DEPTH = 128;

    function composedParentId(node, fallbackParentId) {
      if (fallbackParentId !== null) return fallbackParentId;
      var anc = parentElementOf(node);
      while (anc) {
        var aid = parentIds.get(anc);
        if (aid !== undefined) return aid;
        anc = parentElementOf(anc);
      }
      return null;
    }

    function push(entry) {
      charsLeft -= sentSize(entry);
      var fits = elements.length < maxElements && charsLeft >= 0;
      if (!fits) omittedCap += 1;
      else elements.push(entry);
      if (fits && unsaid.length > 0) entry.unsaid = unsaid.splice(0);
      return fits;
    }
    function addText(node, parentId, raw) {
      // A log can be one text. A read delivers less than half of this, and so never the place where it is cut.
      if (raw.length > 250000) {
        textCut = true;
        if (!flow.pre) raw = raw.replace(/\s+/g, function (space) { return space.indexOf("\n") < 0 ? " " : "\n"; });
        raw = raw.slice(0, 250000);
      }
      var piece = readPiece(raw);
      if (!piece) return;
      piece.frameId = frame.id;
      piece.backendNodeId = getOrAssignId(node);
      piece.parentBackendNodeId = parentId;
      push(piece);
    }

    // A picture, an icon button or a box with a label reads as its name.
    function addName(el, tag, role, parentId) {
      var named = isActing(el, role) ? nameOf(el, tag, role) : { extra: true };
      if (!named.extra) addText(el, parentId, " " + named.name + " ");
    }

    function walk(node, parentId, inField, depth, fromSlot) {
      var leave = reading && node && nodeTypeOf(node) === 1 ? enterFlow(node) : null;
      try {
        walkComposed(node, parentId, inField, depth, fromSlot);
      } finally {
        if (leave) leave();
      }
    }

    function addSlottedText(node, parentId) {
      var slottedText = shownWords(node).replace(/\s+/g, " ").trim();
      if (!slottedText) return;
      var textBounds = null;
      try {
        var tr = frame.doc.createRange();
        tr.selectNodeContents(node);
        var trect = tr.getBoundingClientRect();
        if (trect.width < 1 && trect.height < 1) return addUnsaid(parentId, slottedText, true);
        textBounds = tabBounds(trect);
      } catch (e) {}
      var textEntry = {
        frameId: frame.id,
        backendNodeId: getOrAssignId(node),
        parentBackendNodeId: parentId,
        role: "text",
        text: slottedText
      };
      if (textBounds) textEntry.bounds = textBounds;
      push(textEntry);
    }

    // Lists the frame of an <iframe>. inner is its document where this walk can go on.
    function openFrame(el, style) {
      var inner = null;
      var fid = framePrefix + "frame-" + frameIndex;
      frameIndex += 1;
      var innerDoc = null;
      var innerWin = null;
      var innerUrl = "";
      try {
        innerDoc = el.contentDocument;
        innerWin = innerDoc && innerDoc.defaultView;
        innerUrl = innerWin ? innerWin.location.href : "";
      } catch (e) {
        innerDoc = null;
      }
      var frameEntry = { frameId: fid, parentFrameId: frame.id };
      if (!innerDoc) {
        frameEntry.omitted = "cross_origin";
        // Lets the host find this entry again when it may read the frame through its own session.
        frameEntry.ownerBackendNodeId = getOrAssignId(el);
      } else if (frame.depth >= MAX_FRAME_DEPTH || charsLeft < 0) {
        frameEntry.omitted = "unresolved";
      } else {
        frameEntry.url = (innerUrl || attributeOf(el, "src") || "about:blank").slice(0, MAX_ADDRESS);
        charsLeft -= sentSize(frameEntry);
        if (innerWin) inner = innerFrame(el, style, fid, innerDoc, innerWin);
      }
      frames.push(frameEntry);
      return { entry: frameEntry, inner: inner };
    }

    // The hand over an element shows over everything in it. What a button or a link says holds the words of all that.
    function showsHand(el, style, role) {
      if (style.cursor !== "pointer") return false;
      var isOuter = !pointerElements.has(flatParent(el));
      if (!isOuter || NAMED_BY_WORDS.test(role)) pointerElements.add(el);
      return isOuter;
    }
    // A text that is drawn here and only a name says. The host searches it for the parts of a secret and never delivers it.
    // It goes with the next row. isOnlyNamed: without that name nothing would say it.
    function addUnsaid(parentId, words, isOnlyNamed) {
      if (!words) return;
      unsaid.push([words, parentId, isOnlyNamed]);
      charsLeft -= sentSize(words);
    }
    // The picture on a button says what the button's name says.
    function isIcon(el, parentId) {
      if (tagOf(el) !== "SVG" || hasAttribute(el, "role") || hasAttribute(el, "aria-label")) return false;
      return (namesById.get(composedParentId(el, parentId)) || "").indexOf(titleOf(el) || "\n") >= 0;
    }

    // What the row of an element says. control is the hidden field that a label stands for.
    function describe(entry, current, control, fInfo, ownText) {
      var tag = tagOf(current);
      if (control) addUnsaid(entry.backendNodeId, directText(current), false);
      if (fInfo) {
        entry.field = fInfo.field;
        if (fInfo.sensitive) {
          entry.sensitive = true;
        } else {
          var pair = control ? nameOfPair(current, control) : { name: labelForInput(current) };
          var fieldLabel = pair.name;
          if (pair.words) entry.words = true;
          if (control) entry.aside = true;
          if (!fieldLabel && fInfo.field.kind === "file") fieldLabel = "Choose File";
          if (fieldLabel) entry.name = fieldLabel;
          listOptions(current, entry.field);
        }
      } else {
        var named = nameOf(current, tag, entry.role);
        var name = named.name;
        if (name) entry.name = name;
        if (named.words) entry.words = true;
        if (!isReadName(current, entry.role, named, ownText)) entry.aside = true;
        if (ownText && ownText !== unmarked(name)) entry.text = ownText;
        else if (ownText) entry.own = true;
        if (tag === "A" && current.href) entry.href = String(current.href).slice(0, MAX_ADDRESS);
      }
    }

    // inField: false, "editable" inside an editable element, or "closed" inside any other field. Nothing in a field is
    // an element of its own.
    function walkComposed(node, parentId, inField, depth, fromSlot) {
      if (!node || depth > MAX_COMPOSED_DEPTH) return;
      if (visitedNodes.has(node)) return;
      visitedNodes.add(node);

      if (nodeTypeOf(node) === 3) {
        if (inField) return;
        if (reading) addText(node, parentId, shownWords(node));
        else if (fromSlot) addSlottedText(node, parentId);
        return;
      }

      if (nodeTypeOf(node) !== 1) return;
      var current = node;
      var tag = tagOf(current);
      if (TEXTLESS_TAGS[tag]) return;

      var style = frame.win.getComputedStyle(current);
      if (!isDisplayed(current, style)) return;
      if (isTransparent(style) && !isUsableTransparent(current, tag, style)) return;
      var hiddenSelf = isHiddenSelf(style);
      // The tools a page puts inside its editor are not part of the text.
      if (inField === "editable" && current.isContentEditable === false) inField = false;

      if (tag === "SLOT" && typeof current.assignedNodes === "function") {
        var slotted = current.assignedNodes({ flatten: true });
        if (!slotted || slotted.length === 0) slotted = current.childNodes || [];
        for (var si = 0; si < slotted.length; si += 1) {
          walk(slotted[si], parentId, inField, depth + 1, !hiddenSelf);
        }
        return;
      }
      if (tag === "IFRAME" && hiddenSelf) return;
      var opened = tag === "IFRAME" && !skipInlineIframes ? openFrame(current, style) : null;
      var inner = opened && opened.inner;

      var control = reading || inField ? null : hiddenControl(current);
      var role = computeRole(control || current);
      var fInfo = inField ? null : fieldInfo(control || current, control ? frame.win.getComputedStyle(control) : style);
      var shadow = shadowRootOf(current);
      var hasShadow = Boolean(shadow);
      var ownText = (fInfo || hasShadow) ? "" : directText(current);
      var isInteractive = fInfo !== null || isActing(current, role);

      var saidBefore = said;
      var nextParentId = parentId;
      var nextInField = inField;
      if (fInfo && !control) nextInField = fInfo.field.kind === "contenteditable" && !fInfo.sensitive ? "editable" : "closed";
      // The words of a button or a link in a box of their own say nothing its name does not.
      var repeatsParent =
        !isInteractive && role === "generic" && ownText !== "" && namesById.get(composedParentId(current, parentId)) === ownText;

      var hand = !reading && !inField && showsHand(current, style, role);
      var wasInTitle = inTitle;
      inTitle = inTitle || isPictureTitle(current);

      if (!reading && !inField && !hiddenSelf && (repeatsParent || inTitle)) addUnsaid(composedParentId(current, parentId), ownText, false);
      else if (!reading && !inField && !hiddenSelf && !isIcon(current, parentId) && (isInteractive || ownText) || reading && fInfo && !hiddenSelf) {
        if (elements.length >= maxElements) {
          omittedCap += 1;
        } else {
          var backendNodeId = getOrAssignId(current);
          parentIds.set(current, backendNodeId);
          var parentBackendNodeId = composedParentId(current, parentId);
          var rect = boxOf(current);
          var bounds = tabBounds(rect);
          var states = computeStates(control || current, rect, style);
          if (hand) states.push("pointer");
          if (isInteractive && states.indexOf("offscreen") === -1 && isOccluded(current, rect, style)) states.push("occluded");

          var entry = {
            frameId: frame.id,
            backendNodeId: backendNodeId,
            parentBackendNodeId: parentBackendNodeId,
            role: role,
            bounds: bounds
          };
          if (states.length > 0) entry.states = states;
          if (/^H[1-6]$/.test(tag)) entry.level = Number(tag.slice(1));

          describe(entry, current, control, fInfo, ownText);

          if (reading) readField(entry);
          if (push(entry)) {
            nextParentId = backendNodeId;
            if (entry.name) namesById.set(backendNodeId, unmarked(entry.name));
          }
        }
      }

      if (inner) {
        var outer = frame;
        frame = inner;
        try {
          trackDocument(inner.doc);
          walk(inner.doc.body || inner.doc.documentElement, nextParentId, false, 0, false);
        } catch (e) {
          // The frame's document went away under the walk: report it as unread, never half read.
          opened.entry.omitted = "unresolved";
        } finally {
          frame = outer;
        }
        return;
      }
      if (hasShadow) {
        watch(shadow);
        // Only a name around it shows this text.
        if (!reading && !inField && !hiddenSelf && !fInfo) addUnsaid(nextParentId, directText(shadow), true);
      }
      var kids = childNodesOf(shadow || current);
      for (var ci = 0; ci < kids.length; ci += 1) {
        walk(kids[ci], nextParentId, nextInField, depth + (hasShadow ? 2 : 1), false);
      }
      inTitle = wasInTitle;
      if (reading && said === saidBefore && !fInfo && !inField) addName(current, tag, role, parentId);
    }

    walk(root, null, false, 0, false);
    if (unsaid.length > 0 && elements.length > 0) elements[elements.length - 1].after = unsaid;
  }

  countUnseenChanges();
  return {
    domGeneration: reg.generation,
    scrolled: rootFrameId === "main" ? scrolledTo(document.scrollingElement) : undefined,
    unseenChanges: reg.unseen,
    hasTicked: Boolean(reg.hasTicked),
    url: location.href.slice(0, MAX_ADDRESS),
    title: (document.title || "").slice(0, MAX_ADDRESS),
    contentType: isPdf ? "application/pdf" : undefined,
    frames: frames,
    elements: elements,
    omittedCap: omittedCap,
    textCut: textCut || charsLeft < 0,
    spent: charsLeft < 0
  };
})
