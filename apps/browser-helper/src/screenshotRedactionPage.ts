// Isolated-world page script for capture-time screenshot redaction in @goat2/browser-helper.
// Adapted from apps/desktop/src/preview/captureRedactionPage.ts (plain script string so
// apps/browser-helper compiles with Node-only TS types). Masks all form controls, contenteditable
// fields, and frame-hosting elements by default; Node decides what to reveal/mask using
// @goat2/secret-redaction + observation.ts; verifies computed styles with inline !important
// fallback and MutationObserver; restores DOM completely on cleanup.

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
}

export const SCREENSHOT_REDACTION_PAGE_SCRIPT = `(function(showAttribute, maskAttribute, key) {
  var scope = globalThis;
  if (scope[key] !== undefined) return true;
  var FIELDS = 'input, textarea, select, [contenteditable]:not([contenteditable="false"])';
  var OWNERS = "iframe, frame, object, embed";
  var pad = ":not(#" + key + "a):not(#" + key + "b):not(#" + key + "c)";
  var hiddenText =
    "color: transparent !important; -webkit-text-fill-color: transparent !important; text-shadow: none !important; " +
    "-webkit-text-stroke-width: 0 !important; caret-color: transparent !important; fill: transparent !important; stroke: none !important; " +
    "transition: none !important; animation: none !important; forced-color-adjust: none !important;";
  var field = ":is(" + FIELDS + "):not([" + showAttribute + "])" + pad;
  var masked = "[" + maskAttribute + "]" + pad;
  var css =
    field + ", " + field + " *, " + masked + ", " + masked + " *, " + field + "::selection, " + masked + "::selection, " + field + "::first-line, " +
    masked + "::first-line { " + hiddenText + " }\\n" +
    field + " { background: #808080 !important; }\\n" +
    ":is(" + OWNERS + "):not([" + showAttribute + "])" + pad + " { visibility: hidden !important; transition: none !important; animation: none !important; forced-color-adjust: none !important; }\\n";
  var sheet = new CSSStyleSheet();
  sheet.replaceSync(css);
  var expectedRuleCount = sheet.cssRules.length;

  var roots = new Set();
  var shownElements = new Set();
  var shownValues = new Map();
  var maskedElements = new Set();
  var changedFields = new Set();
  var inlineMasks = new Map();
  var fields = [];
  var fieldValues = [];
  var texts = [];
  var collected = false;
  var mutations = 0;
  var forgedShow = 0;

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
    if (element instanceof HTMLElement && element.isContentEditable) return element.textContent || "";
    return "";
  }
  function unshow(element) {
    runInternal(function() {
      element.removeAttribute(showAttribute);
    });
    shownElements.delete(element);
    shownValues.delete(element);
    changedFields.add(element);
  }
  var SKIPPED_PARENTS = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "TEXTAREA", "OPTION", "TITLE", "DESC", "METADATA"]);
  var NON_TEXT_SVG_DESCENDANTS = new Set([
    "LINEARGRADIENT", "RADIALGRADIENT", "STOP", "FILTER", "CLIPPATH", "MASK", "PATTERN", "MARKER",
    "FECOLORMATRIX", "FEGAUSSIANBLUR", "FEOFFSET", "FEBLEND", "FECOMPOSITE", "FEMERGE", "FEMERGENODE", "FEFLOOD", "FEDROPSHADOW"
  ]);
  function isSkippedElement(element) {
    var cur = element;
    while (cur) {
      if (SKIPPED_PARENTS.has(String(cur.tagName || "").toUpperCase())) return true;
      cur = cur.parentElement || null;
    }
    return false;
  }
  function isNonTextSvgDescendant(element) {
    return typeof SVGElement !== "undefined" && element instanceof SVGElement && NON_TEXT_SVG_DESCENDANTS.has(String(element.tagName || "").toUpperCase());
  }
  function maskText(node) {
    var parent = node.parentNode;
    var target = parent instanceof Element ? parent : parent instanceof ShadowRoot ? parent.host : null;
    if (!target || isSkippedElement(target)) return;
    runInternal(function() {
      target.setAttribute(maskAttribute, "");
    });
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
      mutations += 1;
      if (record.type === "characterData") maskText(record.target);
      else if (record.type === "childList") {
        for (var j = 0; j < record.addedNodes.length; j += 1) {
          var added = record.addedNodes[j];
          if (added.nodeType === Node.TEXT_NODE) maskText(added);
          else if (added instanceof Element || added instanceof DocumentFragment) eachText(added, maskText);
        }
      } else if (record.type === "attributes" && record.target instanceof Element) {
        var element = record.target;
        if (record.attributeName === maskAttribute) {
          if (maskedElements.has(element) && !element.hasAttribute(maskAttribute)) {
            runInternal(function() { element.setAttribute(maskAttribute, ""); });
          }
        } else if (record.attributeName === showAttribute) {
          if (!shownElements.has(element) && element.hasAttribute(showAttribute)) {
            forgedShow += 1;
            runInternal(function() { element.removeAttribute(showAttribute); });
          } else if (shownElements.has(element) && !element.hasAttribute(showAttribute)) {
            unshow(element);
          }
        } else if (shownElements.has(element)) {
          unshow(element);
        }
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
    attributeFilter: [showAttribute, maskAttribute, "style", "value", "type", "autocomplete", "name", "id", "multiple", "size", "aria-label", "aria-labelledby", "placeholder", "title", "contenteditable"]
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
    runInternal(function() {
      var preMarked = root.querySelectorAll("[" + showAttribute + "], [" + maskAttribute + "]");
      for (var p = 0; p < preMarked.length; p += 1) {
        if (!shownElements.has(preMarked[p])) preMarked[p].removeAttribute(showAttribute);
        if (!maskedElements.has(preMarked[p])) preMarked[p].removeAttribute(maskAttribute);
      }
    });
    root.adoptedStyleSheets = root.adoptedStyleSheets.concat([sheet]);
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
        root.adoptedStyleSheets = root.adoptedStyleSheets.filter(function(adopted) { return adopted !== sheet; });
        roots.delete(root);
      }
    });
  }
  function isNonRenderedFlatTree(element) {
    var style = getComputedStyle(element);
    if (style.display !== "") return false;
    if (typeof element.getClientRects !== "function") return false;
    return element.getClientRects().length === 0;
  }

  var TEXT_PROPERTIES = [
    ["color", "transparent"],
    ["-webkit-text-fill-color", "transparent"],
    ["text-shadow", "none"],
    ["-webkit-text-stroke-width", "0px"],
    ["caret-color", "transparent"],
    ["fill", "transparent"],
    ["stroke", "none"],
    ["transition", "none"],
    ["animation", "none"],
    ["forced-color-adjust", "none"]
  ];
  var OWNER_PROPERTIES = [
    ["visibility", "hidden"],
    ["transition", "none"],
    ["animation", "none"],
    ["forced-color-adjust", "none"]
  ];
  function textHidden(element) {
    var style = getComputedStyle(element);
    if (
      typeof SVGElement !== "undefined" &&
      element instanceof SVGElement &&
      String(element.tagName || "").toUpperCase() !== "FOREIGNOBJECT"
    ) {
      var fill = style.fill || (typeof style.getPropertyValue === "function" ? style.getPropertyValue("fill") : "") || "";
      var stroke = style.stroke || (typeof style.getPropertyValue === "function" ? style.getPropertyValue("stroke") : "") || "";
      var fillOk = fill === "rgba(0, 0, 0, 0)" || fill === "transparent" || fill === "none";
      var strokeOk = stroke === "none" || stroke === "rgba(0, 0, 0, 0)" || stroke === "transparent" || stroke === "";
      return fillOk && strokeOk;
    }
    return (
      style.getPropertyValue("-webkit-text-fill-color") === "rgba(0, 0, 0, 0)" &&
      style.textShadow === "none" &&
      style.getPropertyValue("-webkit-text-stroke-width") === "0px"
    );
  }
  function ownerHidden(element) {
    return getComputedStyle(element).visibility === "hidden";
  }
  function forceInline(element, properties) {
    var isStylable = element instanceof HTMLElement || (typeof SVGElement !== "undefined" && element instanceof SVGElement);
    if (!isStylable) return;
    if (!inlineMasks.has(element)) inlineMasks.set(element, element.getAttribute("style"));
    runInternal(function() {
      for (var i = 0; i < properties.length; i += 1) {
        element.style.setProperty(properties[i][0], properties[i][1], "important");
      }
    });
  }
  function all(selector) {
    pruneDisconnectedRoots();
    var out = [];
    roots.forEach(function(root) {
      var list = root.querySelectorAll(selector);
      for (var i = 0; i < list.length; i += 1) out.push(list[i]);
    });
    return out;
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
      var collected = [];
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
          collected.push({ index: texts.length, text: value });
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
        texts: collected,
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
        runInternal(function() {
          element.setAttribute(showAttribute, "");
        });
      }
      for (var j = 0; j < decision.mask.length; j += 1) {
        var text = texts[decision.mask[j]];
        if (text) maskText(text);
      }
      if (decision.maskAllText) {
        roots.forEach(function(root) {
          eachText(root, maskText);
        });
      }
      return true;
    },
    showOwner: function(element) {
      if (!(element instanceof Element) || !element.matches(OWNERS)) return false;
      shownElements.add(element);
      runInternal(function() {
        element.setAttribute(showAttribute, "");
      });
      return true;
    },
    verify: function() {
      var pending = observer.takeRecords();
      if (pending.length > 0) handleRecords(pending);
      pruneDisconnectedRoots();
      var forced = 0;
      var failures = 0;
      var unshown = 0;
      var observedMutations = mutations;
      mutations = 0;
      // Verify the masking CSSStyleSheet was not removed, disabled, or mutated via CSSOM.
      if (sheet.disabled || sheet.cssRules.length !== expectedRuleCount) {
        sheet.disabled = false;
        sheet.replaceSync(css);
        forgedShow += 1;
        forced += 1;
      }
      roots.forEach(function(root) {
        if (root.adoptedStyleSheets.indexOf(sheet) === -1) {
          root.adoptedStyleSheets = root.adoptedStyleSheets.concat([sheet]);
          forgedShow += 1;
          forced += 1;
        }
      });
      // Never trust the page-writable showAttribute: strip any attribute on elements not in our
      // isolated-world shownElements Set and fail closed (forgedShow > 0).
      var attrShown = all("[" + showAttribute + "]");
      for (var s = 0; s < attrShown.length; s += 1) {
        if (!shownElements.has(attrShown[s])) {
          runInternal(function() {
            attrShown[s].removeAttribute(showAttribute);
          });
          forgedShow += 1;
          forced += 1;
        }
      }
      shownValues.forEach(function(value, element) {
        if (shownElements.has(element) && valueOf(element) !== value) {
          unshow(element);
          unshown += 1;
        }
      });
      function check(element, hidden, properties) {
        if (!element.isConnected || isNonRenderedFlatTree(element)) return;
        if (hidden(element)) return;
        forced += 1;
        forceInline(element, properties);
        if (!hidden(element)) failures += 1;
      }
      var allFields = all(FIELDS);
      for (var i = 0; i < allFields.length; i += 1) {
        var fEl = allFields[i];
        if (!fEl.isConnected) continue;
        if (!shownElements.has(fEl)) {
          if (fEl.hasAttribute(showAttribute)) {
            runInternal(function() { fEl.removeAttribute(showAttribute); });
            forced += 1;
          }
          check(fEl, textHidden, TEXT_PROPERTIES);
          if (fEl instanceof HTMLElement && fEl.isContentEditable) {
            var descendants = fEl.querySelectorAll("*");
            for (var d = 0; d < descendants.length; d += 1) {
              var desc = descendants[d];
              if (!desc.isConnected || isNonRenderedFlatTree(desc) || isSkippedElement(desc) || isNonTextSvgDescendant(desc)) continue;
              check(desc, textHidden, TEXT_PROPERTIES);
            }
          }
        }
      }
      var maskedSet = new Set(all("[" + maskAttribute + "]"));
      maskedElements.forEach(function(el) { maskedSet.add(el); });
      maskedSet.forEach(function(el) {
        if (!el.isConnected || isNonRenderedFlatTree(el) || isSkippedElement(el)) return;
        check(el, textHidden, TEXT_PROPERTIES);
        var mDesc = el.querySelectorAll("*");
        for (var md = 0; md < mDesc.length; md += 1) {
          var child = mDesc[md];
          if (!child.isConnected || isNonRenderedFlatTree(child) || isSkippedElement(child) || isNonTextSvgDescendant(child)) continue;
          check(child, textHidden, TEXT_PROPERTIES);
        }
      });
      var allOwners = all(OWNERS);
      for (var k = 0; k < allOwners.length; k += 1) {
        if (!allOwners[k].isConnected) continue;
        if (!shownElements.has(allOwners[k])) {
          if (allOwners[k].hasAttribute(showAttribute)) {
            runInternal(function() { allOwners[k].removeAttribute(showAttribute); });
            forced += 1;
          }
          check(allOwners[k], ownerHidden, OWNER_PROPERTIES);
        }
      }
      return { ok: failures === 0 && forgedShow === 0, forced: forced, failures: failures, unshown: unshown, mutations: observedMutations };
    },
    cleanup: function() {
      observer.disconnect();
      roots.forEach(function(root) {
        root.removeEventListener("input", onInput, true);
        root.removeEventListener("change", onInput, true);
        root.adoptedStyleSheets = root.adoptedStyleSheets.filter(function(adopted) { return adopted !== sheet; });
      });
      var marked = new Set(all("[" + showAttribute + "], [" + maskAttribute + "]"));
      shownElements.forEach(function(el) { marked.add(el); });
      maskedElements.forEach(function(el) { marked.add(el); });
      marked.forEach(function(el) {
        el.removeAttribute(showAttribute);
        el.removeAttribute(maskAttribute);
      });
      inlineMasks.forEach(function(styleText, element) {
        if (styleText === null) element.removeAttribute("style");
        else element.setAttribute("style", styleText);
      });
      inlineMasks.clear();
      shownValues.clear();
      roots.clear();
      delete scope[key];
      return true;
    }
  };
  return true;
})`;
