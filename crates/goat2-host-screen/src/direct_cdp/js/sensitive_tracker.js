(function () {
  var TRACKER_KEY = "__goat2_sensitive_tracker__";
  if (globalThis[TRACKER_KEY] && globalThis[TRACKER_KEY].version === 1) {
    try {
      globalThis[TRACKER_KEY].ensureDocument(document);
    } catch (_) {}
    return;
  }

  var SENSITIVE_AC = /\b(?:current-password|new-password|one-time-code|cc-number|cc-csc|cc-exp|cc-exp-month|cc-exp-year|cc-name)\b/i;

  function safeGetter(proto, prop) {
    try {
      var desc = proto ? Object.getOwnPropertyDescriptor(proto, prop) : null;
      return desc && typeof desc.get === "function" ? desc.get : null;
    } catch (_) {
      return null;
    }
  }

  var nativeInputValue = safeGetter(typeof HTMLInputElement !== "undefined" ? HTMLInputElement.prototype : null, "value");
  var nativeInputType = safeGetter(typeof HTMLInputElement !== "undefined" ? HTMLInputElement.prototype : null, "type");
  var nativeTextareaValue = safeGetter(typeof HTMLTextAreaElement !== "undefined" ? HTMLTextAreaElement.prototype : null, "value");
  var nativeTagName = safeGetter(typeof Element !== "undefined" ? Element.prototype : null, "tagName");
  var nativeTextContent = safeGetter(typeof Node !== "undefined" ? Node.prototype : null, "textContent");
  var nativeGetAttribute = typeof Element !== "undefined" && Element.prototype && typeof Element.prototype.getAttribute === "function"
    ? Element.prototype.getAttribute
    : null;
  var nativeGetComputedStyle = typeof window !== "undefined" && typeof window.getComputedStyle === "function"
    ? window.getComputedStyle.bind(window)
    : null;

  var docSets = new WeakMap();
  var observedDocs = new WeakSet();

  function getDocSet(doc) {
    var key = doc || document;
    if (!key || typeof key !== "object") return null;
    var set = docSets.get(key);
    if (!set) {
      set = new WeakSet();
      docSets.set(key, set);
    }
    return set;
  }

  function readAttr(el, name) {
    try {
      if (nativeGetAttribute) return nativeGetAttribute.call(el, name);
      if (el && typeof el.getAttribute === "function") return el.getAttribute(name);
    } catch (_) {}
    return null;
  }

  function readTag(el) {
    try {
      if (nativeTagName) return String(nativeTagName.call(el) || "").toUpperCase();
      return String((el && el.tagName) || "").toUpperCase();
    } catch (_) {
      return "";
    }
  }

  function readInputType(el) {
    try {
      var attrType = readAttr(el, "type");
      if (typeof attrType === "string" && attrType.trim()) return attrType.trim().toLowerCase();
      if (nativeInputType) return String(nativeInputType.call(el) || "text").toLowerCase();
    } catch (_) {}
    return "text";
  }

  function readInputValue(el) {
    try {
      var tag = readTag(el);
      if (tag === "INPUT" && nativeInputValue) {
        var iv = nativeInputValue.call(el);
        return typeof iv === "string" ? iv : "";
      }
      if (tag === "TEXTAREA" && nativeTextareaValue) {
        var tv = nativeTextareaValue.call(el);
        return typeof tv === "string" ? tv : "";
      }
      if (el && typeof el.value === "string") return el.value;
    } catch (_) {}
    return "";
  }

  function readTextContent(node) {
    try {
      if (nativeTextContent) return String(nativeTextContent.call(node) || "");
      return String((node && node.textContent) || "");
    } catch (_) {
      return "";
    }
  }

  function isCurrentlySensitive(el) {
    try {
      if (!el || el.nodeType !== 1) return false;
      var tag = readTag(el);
      if (tag === "INPUT") {
        var t = readInputType(el);
        if (t === "password") return true;
      }
      var ac = readAttr(el, "autocomplete") || "";
      if (ac && SENSITIVE_AC.test(ac)) return true;
      if (nativeGetComputedStyle) {
        var st = nativeGetComputedStyle(el);
        var sec = String(st ? (st.getPropertyValue("-webkit-text-security") || st.webkitTextSecurity || "") : "").trim().toLowerCase();
        if (sec && sec !== "none") return true;
      }
    } catch (_) {}
    return false;
  }

  function markElement(el) {
    try {
      if (!el || el.nodeType !== 1) return;
      var set = getDocSet(el.ownerDocument || document);
      if (set) set.add(el);
    } catch (_) {}
  }

  function markIfSensitive(el) {
    try {
      if (!el || el.nodeType !== 1) return false;
      var set = getDocSet(el.ownerDocument || document);
      if (set && set.has(el)) return true;
      if (isCurrentlySensitive(el)) {
        if (set) set.add(el);
        return true;
      }
    } catch (_) {}
    return false;
  }

  function isTrackedSensitive(el) {
    try {
      if (!el || el.nodeType !== 1) return false;
      var set = getDocSet(el.ownerDocument || document);
      if (set && set.has(el)) return true;
      return markIfSensitive(el);
    } catch (_) {
      return false;
    }
  }

  function scanRoot(root) {
    try {
      if (!root || typeof root.querySelectorAll !== "function") return;
      var fields = root.querySelectorAll("input, textarea, [autocomplete]");
      for (var i = 0; i < fields.length; i += 1) {
        try {
          markIfSensitive(fields[i]);
        } catch (_) {}
      }
    } catch (_) {}
  }

  function ensureDocument(doc) {
    var targetDoc = doc || document;
    if (!targetDoc || typeof targetDoc !== "object") return;
    getDocSet(targetDoc);
    scanRoot(targetDoc);
    if (observedDocs.has(targetDoc) || typeof MutationObserver !== "function") return;
    observedDocs.add(targetDoc);
    try {
      var observer = new MutationObserver(function (records) {
        for (var i = 0; i < records.length; i += 1) {
          try {
            var r = records[i];
            if (r.type === "attributes" && r.target && r.target.nodeType === 1) {
              var oldVal = String(r.oldValue || "");
              if (
                (r.attributeName === "type" && oldVal.trim().toLowerCase() === "password") ||
                (r.attributeName === "autocomplete" && SENSITIVE_AC.test(oldVal))
              ) {
                markElement(r.target);
              } else {
                markIfSensitive(r.target);
              }
            } else if (r.type === "childList" && r.addedNodes) {
              for (var j = 0; j < r.addedNodes.length; j += 1) {
                var added = r.addedNodes[j];
                if (added && added.nodeType === 1) {
                  markIfSensitive(added);
                  scanRoot(added);
                }
              }
            }
          } catch (_) {}
        }
      });
      var obsRoot = targetDoc.documentElement || targetDoc;
      observer.observe(obsRoot, {
        subtree: true,
        childList: true,
        attributes: true,
        attributeFilter: ["type", "autocomplete"],
        attributeOldValue: true
      });
    } catch (_) {}
  }

  globalThis[TRACKER_KEY] = {
    version: 1,
    ensureDocument: ensureDocument,
    scanRoot: scanRoot,
    markIfSensitive: markIfSensitive,
    isTrackedSensitive: isTrackedSensitive,
    readAttr: readAttr,
    readTag: readTag,
    readInputType: readInputType,
    readInputValue: readInputValue,
    readTextContent: readTextContent
  };

  try {
    ensureDocument(document);
  } catch (_) {}
})();
