// Isolated-world page script for zero-DOM-mutation screenshot redaction in @goat2/browser-helper (B033).
// Plain script string so apps/browser-helper compiles with Node-only TS types.
//
// Zero-DOM-mutation invariant (B033):
// - Removes [contenteditable] from FIELDS (contenteditable text is still scanned via eachText + Range.getClientRects).
// - NEVER calls setAttribute, removeAttribute, or style.setProperty on any node inside <body> or [contenteditable],
//   and NEVER mutates adoptedStyleSheets.
// - Capture mode (liveOverlay !== true): tracks shown/masked nodes in isolated-world JS Sets/WeakSets and returns
//   viewport/overflow-clipped CSS DOMRects + DPR + child iframe offsets so host-side pngRedaction.ts paints opaque
//   #808080 boxes directly onto the captured PNG buffer (fail-closed).
// - Live JPEG frame mode (liveOverlay === true): renders opaque #808080 boxes inside a single fixed,
//   pointer-events:none, closed-ShadowRoot overlay attached to document.documentElement (never inside <body> or
//   [contenteditable]), removed cleanly in cleanup().

export interface RedactionRect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface CollectedField {
  readonly index: number;
  readonly type: string | null;
  readonly autocomplete: string | null;
  readonly name: string | null;
  readonly id: string | null;
  readonly ariaLabel: string | null;
  readonly placeholder: string | null;
  readonly title?: string | null;
  readonly labelTexts?: ReadonlyArray<string>;
  readonly maskedByCss: boolean;
  readonly value: string;
}

export interface CollectedText {
  readonly index: number;
  readonly text: string;
}

export interface CollectedFrame {
  readonly fields: ReadonlyArray<CollectedField>;
  readonly texts: ReadonlyArray<CollectedText>;
  readonly used: number;
  readonly overflow: boolean;
}

export interface FrameDecision {
  readonly show: ReadonlyArray<number>;
  readonly mask: ReadonlyArray<number>;
  readonly maskAllText: boolean;
}

export interface FrameVerification {
  readonly ok: boolean;
  readonly forced: number;
  readonly failures: number;
  readonly unshown: number;
  readonly mutations: number;
  readonly rects?: ReadonlyArray<RedactionRect>;
  readonly childFrameRects?: Readonly<Record<string, RedactionRect>>;
  readonly dpr?: number;
  readonly viewportWidth?: number;
  readonly viewportHeight?: number;
}

export const SCREENSHOT_REDACTION_PAGE_SCRIPT = `(function(_showAttribute, _maskAttribute, key, liveOverlay) {
  var scope = globalThis;
  if (scope[key] !== undefined) return true;
  var useOverlay = liveOverlay === true;
  var FIELDS = 'input, textarea, select';
  var OWNERS = "iframe, frame, object, embed";

  var roots = new Set();
  var shownElements = new WeakSet();
  var shownValues = new Map();
  var shownOwners = new WeakSet();
  var ownerByFrameId = new Map();
  var maskedTextNodes = new Set();
  var maskedElements = new Set();
  var changedFields = new WeakSet();
  var maskAllTextFlag = false;
  var fields = [];
  var fieldValues = [];
  var texts = [];
  var collected = false;
  var mutations = 0;

  var overlayHost = null;
  var overlayShadow = null;
  var overlayLayer = null;
  var overlayBoxes = [];
  var knownTopLayer = new Set();
  var topLayerPromotionFailed = false;
  var frozenGeom = null;
  var animDriftedSinceFreeze = false;
  var captureWatchFrame = 0;
  var pausedAnimations = [];

  function isOverlayInTopLayer() {
    if (!overlayHost) return false;
    try {
      return typeof overlayHost.matches === "function" && overlayHost.matches(":popover-open");
    } catch (e) {
      return false;
    }
  }
  function otherTopLayerElements() {
    try {
      if (typeof document.querySelectorAll !== "function") return [];
      var nodes = document.querySelectorAll(":modal, :popover-open");
      var out = [];
      for (var i = 0; i < nodes.length; i += 1) {
        if (nodes[i] !== overlayHost) out.push(nodes[i]);
      }
      return out;
    } catch (e) {
      return [];
    }
  }
  function ensureOverlayTopmost(forceRepromote) {
    var others = otherTopLayerElements();
    knownTopLayer.forEach(function(el) {
      if (others.indexOf(el) === -1) knownTopLayer.delete(el);
    });
    var hasNew = false;
    for (var i = 0; i < others.length; i += 1) {
      if (!knownTopLayer.has(others[i])) { hasNew = true; break; }
    }
    if (!overlayHost) return others.length === 0;
    if (forceRepromote || hasNew || !isOverlayInTopLayer()) {
      if (typeof overlayHost.showPopover !== "function") {
        topLayerPromotionFailed = others.length > 0;
        return others.length === 0;
      }
      try {
        if (isOverlayInTopLayer() && typeof overlayHost.hidePopover === "function") {
          runInternal(function() { overlayHost.hidePopover(); });
        }
        runInternal(function() { overlayHost.showPopover(); });
        if (!isOverlayInTopLayer()) {
          topLayerPromotionFailed = true;
          return false;
        }
        knownTopLayer.clear();
        for (var j = 0; j < others.length; j += 1) knownTopLayer.add(others[j]);
        topLayerPromotionFailed = false;
      } catch (e) {
        topLayerPromotionFailed = true;
        return false;
      }
    }
    return others.length === 0 || (isOverlayInTopLayer() && !topLayerPromotionFailed);
  }
  function freezeAnimations() {
    if (typeof document.getAnimations !== "function") return;
    try {
      var list = document.getAnimations();
      for (var i = 0; i < list.length; i += 1) {
        var anim = list[i];
        if (anim.playState === "running") {
          anim.pause();
          pausedAnimations.push({ anim: anim, time: anim.currentTime });
        }
      }
    } catch (e) {
      animDriftedSinceFreeze = true;
    }
  }
  function resumeAnimations() {
    if (captureWatchFrame !== 0 && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(captureWatchFrame);
    }
    captureWatchFrame = 0;
    for (var i = 0; i < pausedAnimations.length; i += 1) {
      try { pausedAnimations[i].anim.play(); } catch (e) {}
    }
    pausedAnimations = [];
  }
  function animationsClean() {
    if (typeof document.getAnimations !== "function") return true;
    try {
      var list = document.getAnimations();
      for (var i = 0; i < list.length; i += 1) {
        if (list[i].playState === "running") return false;
      }
      for (var j = 0; j < pausedAnimations.length; j += 1) {
        var entry = pausedAnimations[j];
        if (entry.anim.playState !== "paused" || entry.anim.currentTime !== entry.time) return false;
      }
      return true;
    } catch (e) {
      return false;
    }
  }

  function ensureOverlay() {
    if (!useOverlay) return true;
    var docEl = document.documentElement;
    if (!docEl || typeof document.createElement !== "function") return false;
    if (!overlayHost) {
      var host = document.createElement("div");
      if (typeof host.attachShadow !== "function") return false;
      if (typeof host.showPopover === "function") {
        runInternal(function() { host.setAttribute("popover", "manual"); });
      }
      var shadow = host.attachShadow({ mode: "closed" });
      var style = document.createElement("style");
      style.textContent =
        ":host { all: initial !important; position: fixed !important; inset: 0 !important; " +
        "margin: 0 !important; padding: 0 !important; border: 0 !important; background: transparent !important; " +
        "width: 100vw !important; height: 100vh !important; pointer-events: none !important; " +
        "z-index: 2147483647 !important; overflow: hidden !important; contain: layout style paint !important; " +
        "display: block !important; visibility: visible !important; opacity: 1 !important; }\\n" +
        ".b { position: fixed !important; background: #808080 !important; pointer-events: none !important; " +
        "box-sizing: border-box !important; margin: 0 !important; padding: 0 !important; border: 0 !important; }\\n";
      var layer = document.createElement("div");
      shadow.appendChild(style);
      shadow.appendChild(layer);
      overlayHost = host;
      overlayShadow = shadow;
      overlayLayer = layer;
    }
    if (overlayHost.parentNode !== docEl) {
      runInternal(function() { docEl.appendChild(overlayHost); });
    }
    return ensureOverlayTopmost(false) && overlayHost.isConnected && overlayHost.parentNode === docEl && overlayShadow !== null;
  }

  function isFormControl(node) {
    return (
      node instanceof HTMLInputElement ||
      node instanceof HTMLTextAreaElement ||
      node instanceof HTMLSelectElement
    );
  }
  function valueOf(element) {
    if (element instanceof HTMLSelectElement) {
      var drawn = element.multiple || element.size > 1 ? Array.from(element.options) : Array.from(element.selectedOptions);
      return drawn.map(function(option) { return option.text; }).join("\\n");
    }
    if (isFormControl(element)) return element.value;
    return "";
  }
  function unshow(element) {
    shownElements.delete(element);
    shownValues.delete(element);
    changedFields.add(element);
  }
  var SKIPPED_PARENTS = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "TEXTAREA", "OPTION", "TITLE", "DESC", "METADATA"]);
  function isSkippedElement(element) {
    var cur = element;
    while (cur) {
      if (cur === overlayHost) return true;
      if (SKIPPED_PARENTS.has(String(cur.tagName || "").toUpperCase())) return true;
      cur = cur.parentElement || null;
    }
    return false;
  }
  function maskText(node) {
    var parent = node.parentNode;
    var target = parent instanceof Element ? parent : parent instanceof ShadowRoot ? parent.host : null;
    if (!target || isSkippedElement(target)) return;
    if (node.nodeType === Node.TEXT_NODE) maskedTextNodes.add(node);
    maskedElements.add(target);
  }
  function eachText(root, visit) {
    var walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (var node = walker.nextNode(); node; node = walker.nextNode()) {
      var parent = node.parentNode;
      if (parent instanceof Element && isSkippedElement(parent)) continue;
      if ((node.nodeValue || "").trim().length === 0) continue;
      if (visit(node) === false) return;
    }
  }

  function handleRecords(records) {
    for (var i = 0; i < records.length; i += 1) {
      var record = records[i];
      if (record.target === overlayHost) continue;
      mutations += 1;
      if (record.type === "characterData") maskText(record.target);
      else if (record.type === "childList") {
        for (var j = 0; j < record.addedNodes.length; j += 1) {
          var added = record.addedNodes[j];
          if (added === overlayHost) continue;
          if (added.nodeType === Node.TEXT_NODE) maskText(added);
          else if (added instanceof Element || added instanceof DocumentFragment) eachText(added, maskText);
        }
      } else if (record.type === "attributes" && record.target instanceof Element) {
        if (shownElements.has(record.target)) unshow(record.target);
      }
    }
  }
  var observer = new MutationObserver(handleRecords);
  var internalDepth = 0;
  function runInternal(fn) {
    if (internalDepth === 0) {
      var pending = observer.takeRecords();
      if (pending.length > 0) handleRecords(pending);
    }
    internalDepth += 1;
    try {
      return fn();
    } finally {
      if (internalDepth === 1) {
        observer.takeRecords();
      }
      internalDepth -= 1;
    }
  }
  var observed = {
    subtree: true,
    childList: true,
    characterData: true,
    attributes: true,
    attributeFilter: ["style", "value", "type", "autocomplete", "name", "id", "multiple", "size", "aria-label", "aria-labelledby", "placeholder", "title"]
  };
  function onInput(event) {
    mutations += 1;
    var path = typeof event.composedPath === "function" ? event.composedPath() : [];
    var target = path[0];
    if (target instanceof Element && shownElements.has(target)) unshow(target);
  }
  function addRoot(root) {
    if (roots.has(root)) return "kept";
    if (!(root instanceof Document) && !(root instanceof ShadowRoot)) return "failed";
    roots.add(root);
    observer.observe(root, observed);
    root.addEventListener("input", onInput, true);
    root.addEventListener("change", onInput, true);
    if (collected) {
      eachText(root, maskText);
    }
    return "added";
  }

  function pruneDisconnectedRoots() {
    Array.from(roots).forEach(function(root) {
      if (root instanceof ShadowRoot && (!root.host || !root.host.isConnected)) {
        root.removeEventListener("input", onInput, true);
        root.removeEventListener("change", onInput, true);
        roots.delete(root);
      }
    });
    Array.from(maskedTextNodes).forEach(function(t) {
      if (!t.isConnected) maskedTextNodes.delete(t);
    });
    Array.from(maskedElements).forEach(function(el) {
      if (!el.isConnected) maskedElements.delete(el);
    });
  }
  function all(selector) {
    pruneDisconnectedRoots();
    var out = [];
    roots.forEach(function(root) {
      var list = root.querySelectorAll(selector);
      for (var i = 0; i < list.length; i += 1) {
        if (list[i] !== overlayHost) out.push(list[i]);
      }
    });
    return out;
  }

  function viewportSize() {
    var winW = typeof window !== "undefined" && typeof window.innerWidth === "number" && window.innerWidth > 0 ? window.innerWidth : 0;
    var winH = typeof window !== "undefined" && typeof window.innerHeight === "number" && window.innerHeight > 0 ? window.innerHeight : 0;
    var docW = document.documentElement && document.documentElement.clientWidth ? document.documentElement.clientWidth : 0;
    var docH = document.documentElement && document.documentElement.clientHeight ? document.documentElement.clientHeight : 0;
    return { width: winW > 0 ? winW : (docW > 0 ? docW : 1280), height: winH > 0 ? winH : (docH > 0 ? docH : 720) };
  }
  function isClipOverflow(val) {
    return val === "hidden" || val === "scroll" || val === "auto" || val === "clip";
  }
  function clipRectToAncestors(raw, startElement, vw, vh) {
    var left = raw.left;
    var top = raw.top;
    var right = raw.right;
    var bottom = raw.bottom;
    if (!Number.isFinite(left) || !Number.isFinite(top) || !Number.isFinite(right) || !Number.isFinite(bottom)) return null;
    left = Math.max(0, left);
    top = Math.max(0, top);
    right = Math.min(vw, right);
    bottom = Math.min(vh, bottom);
    if (right <= left || bottom <= top) return null;
    var cur = startElement;
    var hops = 0;
    while (cur && hops < 64) {
      hops += 1;
      cur = cur.parentElement || (cur.parentNode instanceof ShadowRoot ? cur.parentNode.host : null);
      if (!cur || cur === document.documentElement) break;
      try {
        var cs = getComputedStyle(cur);
        if (isClipOverflow(cs.overflowX) || isClipOverflow(cs.overflowY) || isClipOverflow(cs.overflow)) {
          if (typeof cur.getBoundingClientRect === "function") {
            var cr = cur.getBoundingClientRect();
            if (Number.isFinite(cr.left) && Number.isFinite(cr.top) && Number.isFinite(cr.right) && Number.isFinite(cr.bottom)) {
              left = Math.max(left, cr.left);
              top = Math.max(top, cr.top);
              right = Math.min(right, cr.right);
              bottom = Math.min(bottom, cr.bottom);
              if (right <= left || bottom <= top) return null;
            }
          }
        }
      } catch (e) {}
    }
    return right > left && bottom > top ? { x: left, y: top, width: right - left, height: bottom - top } : null;
  }
  function elementRect(el, vw, vh) {
    try {
      if (typeof el.getBoundingClientRect === "function") {
        var r = el.getBoundingClientRect();
        if (!Number.isFinite(r.left) || !Number.isFinite(r.top) || !Number.isFinite(r.right) || !Number.isFinite(r.bottom)) {
          return { rect: null, failed: true };
        }
        return { rect: clipRectToAncestors(r, el, vw, vh), failed: false };
      }
      if (typeof el.getClientRects === "function") {
        var list = el.getClientRects();
        if (!list || list.length === 0) return { rect: null, failed: false };
        return { rect: clipRectToAncestors(list[0], el, vw, vh), failed: false };
      }
      return { rect: null, failed: false };
    } catch (e) {
      return { rect: null, failed: true };
    }
  }
  function textNodeRects(text, vw, vh) {
    var parent = text.parentNode;
    var ownerEl = parent instanceof Element ? parent : parent instanceof ShadowRoot ? parent.host : null;
    if (!ownerEl || !ownerEl.isConnected || isSkippedElement(ownerEl)) return { rects: [], failed: false };
    try {
      if (typeof document.createRange === "function") {
        var range = document.createRange();
        range.selectNodeContents(text);
        var rawList = range.getClientRects();
        var out = [];
        for (var i = 0; i < rawList.length; i += 1) {
          var r = rawList[i];
          if (!Number.isFinite(r.left) || !Number.isFinite(r.top) || !Number.isFinite(r.right) || !Number.isFinite(r.bottom)) {
            return { rects: [], failed: true };
          }
          var clipped = clipRectToAncestors(r, ownerEl, vw, vh);
          if (clipped) out.push(clipped);
        }
        return { rects: out, failed: false };
      }
      var res = elementRect(ownerEl, vw, vh);
      return { rects: res.rect ? [res.rect] : [], failed: res.failed };
    } catch (e) {
      return { rects: [], failed: true };
    }
  }
  function collectMaskGeometry() {
    var vp = viewportSize();
    var dpr = typeof window !== "undefined" && typeof window.devicePixelRatio === "number" && window.devicePixelRatio > 0 ? window.devicePixelRatio : 1;
    var rects = [];
    var failures = 0;
    var allFields = all(FIELDS);
    for (var i = 0; i < allFields.length; i += 1) {
      var fEl = allFields[i];
      if (!fEl.isConnected || shownElements.has(fEl)) continue;
      var fRes = elementRect(fEl, vp.width, vp.height);
      if (fRes.failed) failures += 1;
      else if (fRes.rect) rects.push(fRes.rect);
    }
    var allOwners = all(OWNERS);
    for (var k = 0; k < allOwners.length; k += 1) {
      var oEl = allOwners[k];
      if (!oEl.isConnected || shownOwners.has(oEl)) continue;
      var oRes = elementRect(oEl, vp.width, vp.height);
      if (oRes.failed) failures += 1;
      else if (oRes.rect) rects.push(oRes.rect);
    }
    var visitedTexts = new Set();
    function pushText(t) {
      if (visitedTexts.has(t)) return;
      visitedTexts.add(t);
      var tRes = textNodeRects(t, vp.width, vp.height);
      if (tRes.failed) failures += 1;
      else {
        for (var ti = 0; ti < tRes.rects.length; ti += 1) rects.push(tRes.rects[ti]);
      }
    }
    if (maskAllTextFlag) {
      roots.forEach(function(root) { eachText(root, pushText); });
    } else {
      maskedTextNodes.forEach(pushText);
      maskedElements.forEach(function(el) {
        if (!el.isConnected || isSkippedElement(el)) return;
        eachText(el, pushText);
      });
    }
    var childFrameRects = {};
    ownerByFrameId.forEach(function(owner, frameId) {
      if (!owner.isConnected || !shownOwners.has(owner)) return;
      try {
        if (typeof owner.getBoundingClientRect !== "function") return;
        var r = owner.getBoundingClientRect();
        if (!Number.isFinite(r.left) || !Number.isFinite(r.top) || !Number.isFinite(r.right) || !Number.isFinite(r.bottom)) return;
        var bl = 0, bt = 0, br = 0, bb = 0;
        try {
          var cs = getComputedStyle(owner);
          bl = (parseFloat(cs.borderLeftWidth) || 0) + (parseFloat(cs.paddingLeft) || 0);
          bt = (parseFloat(cs.borderTopWidth) || 0) + (parseFloat(cs.paddingTop) || 0);
          br = (parseFloat(cs.borderRightWidth) || 0) + (parseFloat(cs.paddingRight) || 0);
          bb = (parseFloat(cs.borderBottomWidth) || 0) + (parseFloat(cs.paddingBottom) || 0);
        } catch (e) {}
        childFrameRects[frameId] = {
          x: r.left + bl,
          y: r.top + bt,
          width: Math.max(0, r.right - r.left - bl - br),
          height: Math.max(0, r.bottom - r.top - bt - bb)
        };
      } catch (e) {}
    });
    return { rects: rects, childFrameRects: childFrameRects, failures: failures, viewportWidth: vp.width, viewportHeight: vp.height, dpr: dpr };
  }
  function syncOverlay(rects) {
    if (!useOverlay) return true;
    if (!ensureOverlay() || !overlayLayer) return false;
    while (overlayBoxes.length < rects.length) {
      var box = document.createElement("div");
      box.className = "b";
      overlayLayer.appendChild(box);
      overlayBoxes.push(box);
    }
    for (var i = 0; i < rects.length; i += 1) {
      var r = rects[i];
      var b = overlayBoxes[i];
      b.style.left = r.x + "px";
      b.style.top = r.y + "px";
      b.style.width = r.width + "px";
      b.style.height = r.height + "px";
      b.style.display = "block";
    }
    for (var j = rects.length; j < overlayBoxes.length; j += 1) {
      overlayBoxes[j].style.display = "none";
    }
    return true;
  }

  function collectLabelTexts(element) {
    var out = [];
    var seen = new Set();
    function pushText(raw) {
      if (!raw || typeof raw !== "string") return;
      var cleaned = raw.replace(/\\s+/g, " ").trim();
      if (cleaned && !seen.has(cleaned)) {
        seen.add(cleaned);
        out.push(cleaned);
      }
    }
    var rootNode = typeof element.getRootNode === "function" ? element.getRootNode() : document;
    var lookupRoot = rootNode && typeof rootNode.getElementById === "function" ? rootNode : document;
    var queryRoot = rootNode && typeof rootNode.querySelector === "function" ? rootNode : document;
    var labelledBy = element.getAttribute("aria-labelledby");
    if (labelledBy) {
      var ids = labelledBy.trim().split(/\\s+/);
      var parts = [];
      for (var i = 0; i < ids.length; i += 1) {
        var ref = lookupRoot.getElementById ? lookupRoot.getElementById(ids[i]) : null;
        if (!ref && lookupRoot !== document && document.getElementById) ref = document.getElementById(ids[i]);
        if (ref && ref.textContent) {
          var t = ref.textContent.replace(/\\s+/g, " ").trim();
          if (t) parts.push(t);
        }
      }
      if (parts.length > 0) pushText(parts.join(" "));
    }
    if (element.labels && element.labels.length > 0) {
      for (var j = 0; j < element.labels.length; j += 1) {
        pushText(element.labels[j] && element.labels[j].textContent);
      }
    }
    var elId = element.getAttribute("id") || element.id || "";
    if (elId) {
      try {
        var escapedId = typeof CSS !== "undefined" && typeof CSS.escape === "function" ? CSS.escape(elId) : elId.replace(/["\\\\]/g, "\\\\$&");
        var selector = 'label[for="' + escapedId + '"]';
        var forLabel = queryRoot.querySelector ? queryRoot.querySelector(selector) : null;
        if (!forLabel && queryRoot !== document && document.querySelector) forLabel = document.querySelector(selector);
        if (forLabel) pushText(forLabel.textContent);
      } catch (e) {}
    }
    if (typeof element.closest === "function") {
      var parentLabel = element.closest("label");
      if (parentLabel) pushText(parentLabel.textContent);
    }
    return out;
  }

  addRoot(document);
  scope[key] = {
    addRoot: addRoot,
    collect: function(budget) {
      collected = true;
      fields = all(FIELDS);
      fieldValues = fields.map(valueOf);
      texts = [];
      var collectedTexts = [];
      var encoder = new TextEncoder();
      var used = 0;
      var overflow = false;
      roots.forEach(function(root) {
        if (overflow) return;
        eachText(root, function(text) {
          var value = text.nodeValue || "";
          var size = encoder.encode(value).length;
          if (used + size > budget) {
            overflow = true;
            return false;
          }
          used += size;
          collectedTexts.push({ index: texts.length, text: value });
          texts.push(text);
          return true;
        });
      });
      return {
        fields: fields.map(function(element, index) {
          var style = getComputedStyle(element);
          var rawTextSec = style ? (style.getPropertyValue("-webkit-text-security") || style.webkitTextSecurity || "") : "";
          var textSec = String(rawTextSec).trim().toLowerCase();
          return {
            index: index,
            type: isFormControl(element) ? element.type : null,
            autocomplete: element.getAttribute("autocomplete"),
            name: element.getAttribute("name"),
            id: element.id || null,
            ariaLabel: element.getAttribute("aria-label"),
            placeholder: element.getAttribute("placeholder"),
            title: element.getAttribute("title"),
            labelTexts: collectLabelTexts(element),
            maskedByCss: textSec !== "" && textSec !== "none",
            value: fieldValues[index] || ""
          };
        }),
        texts: collectedTexts,
        used: used,
        overflow: overflow
      };
    },
    apply: function(decision) {
      for (var i = 0; i < decision.show.length; i += 1) {
        var idx = decision.show[i];
        var element = fields[idx];
        if (!element || changedFields.has(element) || valueOf(element) !== fieldValues[idx]) continue;
        shownElements.add(element);
        shownValues.set(element, fieldValues[idx] || "");
      }
      for (var j = 0; j < decision.mask.length; j += 1) {
        var text = texts[decision.mask[j]];
        if (text) maskText(text);
      }
      if (decision.maskAllText) {
        maskAllTextFlag = true;
        roots.forEach(function(root) {
          eachText(root, maskText);
        });
      }
      resumeAnimations();
      frozenGeom = null;
      animDriftedSinceFreeze = false;
      if (useOverlay) {
        ensureOverlayTopmost(true);
        var g = collectMaskGeometry();
        if (g.failures === 0) syncOverlay(g.rects);
      }
      return true;
    },
    trackOwner: function(element, frameId) {
      if (!(element instanceof Element) || !element.matches(OWNERS)) return false;
      if (typeof frameId === "string" && frameId.length > 0) ownerByFrameId.set(frameId, element);
      return true;
    },
    showOwner: function(element, frameId) {
      if (!(element instanceof Element) || !element.matches(OWNERS)) return false;
      resumeAnimations();
      frozenGeom = null;
      animDriftedSinceFreeze = false;
      shownOwners.add(element);
      if (typeof frameId === "string" && frameId.length > 0) ownerByFrameId.set(frameId, element);
      if (useOverlay) {
        ensureOverlayTopmost(true);
        var g = collectMaskGeometry();
        if (g.failures === 0) syncOverlay(g.rects);
      }
      return true;
    },
    verify: function() {
      var pending = observer.takeRecords();
      if (pending.length > 0) handleRecords(pending);
      pruneDisconnectedRoots();
      var unshown = 0;
      var observedMutations = mutations;
      mutations = 0;
      shownValues.forEach(function(value, element) {
        if (shownElements.has(element) && valueOf(element) !== value) {
          unshow(element);
          unshown += 1;
        }
      });
      var rectEq = function(a, b) {
        return (
          Math.abs(a.x - b.x) <= 0.5 &&
          Math.abs(a.y - b.y) <= 0.5 &&
          Math.abs(a.width - b.width) <= 0.5 &&
          Math.abs(a.height - b.height) <= 0.5
        );
      };
      var geomMatches = function(a, b) {
        if (
          Math.abs(a.dpr - b.dpr) > 0.01 ||
          Math.abs(a.viewportWidth - b.viewportWidth) > 0.5 ||
          Math.abs(a.viewportHeight - b.viewportHeight) > 0.5 ||
          a.rects.length !== b.rects.length
        ) return false;
        for (var i = 0; i < a.rects.length; i += 1) {
          if (!rectEq(a.rects[i], b.rects[i])) return false;
        }
        return true;
      };
      if (frozenGeom === null) freezeAnimations();
      var geom = collectMaskGeometry();
      var failures = geom.failures;
      if (frozenGeom === null) {
        animDriftedSinceFreeze = false;
        frozenGeom = geom;
        if (typeof requestAnimationFrame === "function" && captureWatchFrame === 0) {
          var watchTick = function() {
            if (frozenGeom === null) { captureWatchFrame = 0; return; }
            var sample = collectMaskGeometry();
            if (sample.failures > 0 || !geomMatches(frozenGeom, sample) || !animationsClean()) {
              animDriftedSinceFreeze = true;
            }
            captureWatchFrame = requestAnimationFrame(watchTick);
          };
          captureWatchFrame = requestAnimationFrame(watchTick);
        }
      } else {
        if (
          observedMutations !== 0 ||
          animDriftedSinceFreeze ||
          !animationsClean() ||
          !geomMatches(frozenGeom, geom)
        ) {
          failures += 1;
        }
      }
      if (useOverlay) {
        if (!syncOverlay(geom.rects) || !overlayHost || !overlayHost.isConnected) {
          failures += 1;
        } else {
          var others = otherTopLayerElements();
          var allKnown = true;
          for (var k = 0; k < others.length; k += 1) {
            if (!knownTopLayer.has(others[k])) { allKnown = false; break; }
          }
          if (geom.rects.length > 0 && others.length > 0 && (!isOverlayInTopLayer() || topLayerPromotionFailed || !allKnown)) {
            failures += 1;
          }
          try {
            var cs = getComputedStyle(overlayHost);
            if (cs.display === "none" || cs.visibility === "hidden" || cs.opacity === "0") {
              failures += 1;
            }
          } catch (e) {
            failures += 1;
          }
        }
      }
      return {
        ok: failures === 0,
        forced: 0,
        failures: failures,
        unshown: unshown,
        mutations: observedMutations,
        rects: geom.rects,
        childFrameRects: geom.childFrameRects,
        dpr: geom.dpr,
        viewportWidth: geom.viewportWidth,
        viewportHeight: geom.viewportHeight
      };
    },
    cleanup: function() {
      resumeAnimations();
      frozenGeom = null;
      animDriftedSinceFreeze = false;
      knownTopLayer.clear();
      topLayerPromotionFailed = false;
      observer.disconnect();
      roots.forEach(function(root) {
        root.removeEventListener("input", onInput, true);
        root.removeEventListener("change", onInput, true);
      });
      if (overlayHost && overlayHost.parentNode) {
        overlayHost.parentNode.removeChild(overlayHost);
      }
      overlayHost = null;
      overlayShadow = null;
      overlayLayer = null;
      overlayBoxes.length = 0;
      ownerByFrameId.clear();
      maskedTextNodes.clear();
      maskedElements.clear();
      shownValues.clear();
      roots.clear();
      delete scope[key];
      return true;
    }
  };
  return true;
})`;
