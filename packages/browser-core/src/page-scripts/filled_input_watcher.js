(function () {
  var WATCHER_KEY = "__goat2_filled_input_watcher__";
  if (globalThis[WATCHER_KEY] && globalThis[WATCHER_KEY].version === 1) {
    return globalThis[WATCHER_KEY];
  }

  var DEFAULT_WINDOW_MS = 60000;
  var MAX_ROOT_DEPTH = 32;
  var SENSITIVE_AC = /\b(?:current-password|new-password|one-time-code|cc-number|cc-csc|cc-exp|cc-exp-month|cc-exp-year|cc-name)\b/i;
  var NON_TEXT_INPUT = {
    checkbox: true,
    radio: true,
    button: true,
    submit: true,
    reset: true,
    image: true,
    range: true,
    color: true,
    file: true
  };

  function safeGetter(proto, prop) {
    try {
      var desc = proto ? Object.getOwnPropertyDescriptor(proto, prop) : null;
      return desc && typeof desc.get === "function" ? desc.get : null;
    } catch (_) {
      return null;
    }
  }

  var nativeTagName = safeGetter(typeof Element !== "undefined" ? Element.prototype : null, "tagName");
  var nativeInputType = safeGetter(typeof HTMLInputElement !== "undefined" ? HTMLInputElement.prototype : null, "type");
  var nativeGetAttribute =
    typeof Element !== "undefined" && Element.prototype && typeof Element.prototype.getAttribute === "function"
      ? Element.prototype.getAttribute
      : null;

  var filledInputs = new WeakSet();
  var watchedRoots = new WeakSet();
  var activeCleanups = [];
  var armedUntil = 0;
  var disarmTimer = null;

  function nowMs() {
    try {
      return Date.now();
    } catch (_) {
      return 0;
    }
  }

  function readTag(el) {
    try {
      if (nativeTagName) return String(nativeTagName.call(el) || "").toUpperCase();
      return String((el && el.tagName) || "").toUpperCase();
    } catch (_) {
      return "";
    }
  }

  function readAttr(el, name) {
    try {
      if (nativeGetAttribute) return nativeGetAttribute.call(el, name);
      if (el && typeof el.getAttribute === "function") return el.getAttribute(name);
    } catch (_) {}
    return null;
  }

  function readInputType(el) {
    try {
      var attrType = readAttr(el, "type");
      if (typeof attrType === "string" && attrType.trim()) return attrType.trim().toLowerCase();
      if (nativeInputType) return String(nativeInputType.call(el) || "text").toLowerCase();
    } catch (_) {}
    return "text";
  }

  function isFormEditable(el) {
    try {
      if (!el || el.nodeType !== 1) return false;
      var tag = readTag(el);
      if (tag === "INPUT") return !NON_TEXT_INPUT[readInputType(el)];
      if (tag === "TEXTAREA") return true;
      if (el.isContentEditable === true) return true;
      if (String(readAttr(el, "role") || "").toLowerCase() === "textbox") return true;
    } catch (_) {}
    return false;
  }

  function record(el) {
    try {
      if (!el || el.nodeType !== 1) return false;
      filledInputs.add(el);
      return true;
    } catch (_) {
      return false;
    }
  }

  function isFilledSecret(el) {
    try {
      return Boolean(el && el.nodeType === 1 && filledInputs.has(el));
    } catch (_) {
      return false;
    }
  }

  function isActive() {
    return armedUntil > 0 && nowMs() <= armedUntil;
  }

  function disarm() {
    armedUntil = 0;
    if (disarmTimer !== null) {
      try {
        clearTimeout(disarmTimer);
      } catch (_) {}
      disarmTimer = null;
    }
    var list = activeCleanups;
    activeCleanups = [];
    watchedRoots = new WeakSet();
    for (var i = 0; i < list.length; i += 1) {
      try {
        list[i]();
      } catch (_) {}
    }
  }

  function onFieldActivity(event) {
    try {
      if (!isActive()) {
        disarm();
        return;
      }
      var target = null;
      if (event && typeof event.composedPath === "function") {
        var path = event.composedPath();
        if (path && path.length > 0) target = path[0];
      }
      if (!target && event) target = event.target;
      if (isFormEditable(target)) record(target);
    } catch (_) {}
  }

  function attachSubframeOrShadow(node, depth) {
    if (!node || node.nodeType !== 1 || depth > MAX_ROOT_DEPTH) return;
    if (node.shadowRoot) attachRoot(node.shadowRoot, depth + 1);
    var tag = readTag(node);
    if (tag !== "IFRAME" && tag !== "FRAME") return;
    var bindFrameDoc = function () {
      var childDoc = null;
      try { childDoc = node.contentDocument; } catch (_) { childDoc = null; }
      if (childDoc) attachRoot(childDoc, depth + 1);
    };
    bindFrameDoc();
    if (typeof node.addEventListener === "function") {
      try {
        node.addEventListener("load", bindFrameDoc, true);
        activeCleanups.push(function () {
          try { node.removeEventListener("load", bindFrameDoc, true); } catch (_) {}
        });
      } catch (_) {}
    }
  }

  function inspectSubtree(node, depth) {
    var d = typeof depth === "number" ? depth : 0;
    if (!node || node.nodeType !== 1 || d > MAX_ROOT_DEPTH) return;
    try {
      attachSubframeOrShadow(node, d);
      if (typeof node.querySelectorAll === "function") {
        var descendants = node.querySelectorAll("*");
        for (var i = 0; i < descendants.length; i += 1) {
          attachSubframeOrShadow(descendants[i], d);
        }
      }
    } catch (_) {}
  }

  function handleAttributeMutation(r) {
    if (!r.target || r.target.nodeType !== 1) return;
    var oldVal = String(r.oldValue || "");
    if (
      filledInputs.has(r.target) ||
      (r.attributeName === "type" && oldVal.trim().toLowerCase() === "password") ||
      (r.attributeName === "autocomplete" && SENSITIVE_AC.test(oldVal)) ||
      (r.attributeName === "value" && isFormEditable(r.target))
    ) {
      record(r.target);
    }
  }

  function handleAddedNodes(addedNodes, depth) {
    for (var j = 0; j < addedNodes.length; j += 1) {
      var added = addedNodes[j];
      if (!added || added.nodeType !== 1) continue;
      if (isFormEditable(added)) {
        var t = readTag(added) === "INPUT" ? readInputType(added) : "";
        var ac = readAttr(added, "autocomplete") || "";
        if (t === "password" || SENSITIVE_AC.test(ac) || readAttr(added, "value")) {
          record(added);
        }
      }
      inspectSubtree(added, depth + 1);
    }
  }

  function attachInputListeners(root) {
    if (typeof root.addEventListener !== "function") return;
    root.addEventListener("input", onFieldActivity, true);
    root.addEventListener("change", onFieldActivity, true);
    activeCleanups.push(function () {
      try {
        root.removeEventListener("input", onFieldActivity, true);
        root.removeEventListener("change", onFieldActivity, true);
      } catch (_) {}
    });
  }

  function attachMutationObserver(root, depth) {
    var view = root.defaultView || (root.ownerDocument && root.ownerDocument.defaultView) || globalThis;
    var ObserverCtor = (view && view.MutationObserver) || (typeof MutationObserver === "function" ? MutationObserver : null);
    if (!ObserverCtor) return;
    var observer = new ObserverCtor(function (records) {
      if (!isActive()) {
        disarm();
        return;
      }
      for (var i = 0; i < records.length; i += 1) {
        try {
          var r = records[i];
          if (r.type === "attributes") handleAttributeMutation(r);
          else if (r.type === "childList" && r.addedNodes) handleAddedNodes(r.addedNodes, depth);
        } catch (_) {}
      }
    });
    observer.observe(root, {
      subtree: true,
      childList: true,
      attributes: true,
      attributeFilter: ["type", "autocomplete", "value"],
      attributeOldValue: true
    });
    activeCleanups.push(function () {
      try {
        observer.disconnect();
      } catch (_) {}
    });
  }

  function attachRoot(root, depth) {
    var d = typeof depth === "number" ? depth : 0;
    if (!root || typeof root !== "object" || d > MAX_ROOT_DEPTH) return;
    if (watchedRoots.has(root)) return;
    watchedRoots.add(root);

    try { attachInputListeners(root); } catch (_) {}
    try { attachMutationObserver(root, d); } catch (_) {}
    try {
      if (typeof root.querySelectorAll === "function") {
        var all = root.querySelectorAll("*");
        for (var k = 0; k < all.length; k += 1) attachSubframeOrShadow(all[k], d);
      }
    } catch (_) {}
  }

  function arm(targetEl, durationMs) {
    var ms = typeof durationMs === "number" && durationMs > 0 ? durationMs : DEFAULT_WINDOW_MS;
    if (targetEl && targetEl.nodeType === 1) {
      record(targetEl);
    }
    var nextUntil = nowMs() + ms;
    if (nextUntil > armedUntil) armedUntil = nextUntil;

    try {
      if (typeof document !== "undefined" && document) attachRoot(document, 0);
      if (targetEl && targetEl.ownerDocument && targetEl.ownerDocument !== document) {
        attachRoot(targetEl.ownerDocument, 0);
      }
      if (targetEl && typeof targetEl.getRootNode === "function") {
        var rootNode = targetEl.getRootNode();
        if (rootNode && rootNode !== document) attachRoot(rootNode, 0);
      }
    } catch (_) {}

    if (disarmTimer !== null) {
      try {
        clearTimeout(disarmTimer);
      } catch (_) {}
      disarmTimer = null;
    }
    if (typeof setTimeout === "function") {
      var remaining = Math.max(0, armedUntil - nowMs());
      disarmTimer = setTimeout(function () {
        if (!isActive()) disarm();
      }, remaining + 1);
    }
    return true;
  }

  var api = {
    version: 1,
    DEFAULT_WINDOW_MS: DEFAULT_WINDOW_MS,
    arm: arm,
    record: record,
    isFilledSecret: isFilledSecret,
    isActive: isActive,
    disarm: disarm
  };

  globalThis[WATCHER_KEY] = api;
  return api;
})();
