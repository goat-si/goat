  // Shared scope of observe.js, joined in direct_cdp/scripts.rs.
  // The document being walked. observe.js sets it before the walk and at every frame it enters.
  var frame;

  // Nothing under such an element shows.
  function isDisplayed(el, style) {
    return Boolean(style) && style.display !== "none" && !el.hasAttribute("hidden");
  }
  // Only the element itself: a child can turn its own visibility back on.
  function isHiddenSelf(style) {
    return style.visibility === "hidden" || style.visibility === "collapse";
  }
  function isTransparent(style) {
    return parseFloat(style.opacity || "1") === 0;
  }
  // Pages draw their own checkbox, picker or upload button and keep the native control transparent on top of it or
  // behind its label: it is still what a person uses.
  function isUsableTransparent(el, tag, style) {
    if (tag !== "INPUT" && tag !== "SELECT" && tag !== "TEXTAREA") return false;
    var type = tag === "INPUT" ? (el.getAttribute("type") || "text").toLowerCase() : "";
    if (type === "file" || type === "checkbox" || type === "radio") return true;
    var box = el.getBoundingClientRect();
    if (style.pointerEvents !== "none" && box.width >= 1 && box.height >= 1) return true;
    var labels = el.labels || [];
    for (var i = 0; i < labels.length; i += 1) {
      var labelStyle = frame.win.getComputedStyle(labels[i]);
      var labelBox = labels[i].getBoundingClientRect();
      if (
        isDisplayed(labels[i], labelStyle) && !isHiddenSelf(labelStyle) && !isTransparent(labelStyle) &&
        labelBox.width >= 1 && labelBox.height >= 1
      ) {
        return true;
      }
    }
    return false;
  }

  var TEXTLESS_TAGS = { SCRIPT: true, STYLE: true, NOSCRIPT: true, TEMPLATE: true };
  var FIELD_TAGS = { INPUT: true, TEXTAREA: true, SELECT: true };
  // Longer than any name that is delivered.
  var MAX_NAME_TEXT = 16384;
  function squash(text) {
    return String(text || "").replace(/\s+/g, " ").trim();
  }
  function rawText(node) {
    return squash(node.textContent);
  }
  // Whether node is part of what a sensitive editor holds. Its parts that cannot be edited count too.
  function isInSensitiveEditor(node) {
    for (var up = node.parentElement; up; up = up.parentElement) {
      if (up.isContentEditable !== true) continue;
      var info = fieldInfo(up, frame.win.getComputedStyle(up));
      if (info && info.sensitive) return true;
    }
    return false;
  }
  // The text a person sees in root, without what its fields hold. A label that is hidden as a whole still names what
  // points at it, so everything in a hidden root counts.
  function visibleText(root) {
    var ofElement = root.nodeType === 1;
    if (ofElement && (FIELD_TAGS[root.tagName.toUpperCase()] || root.isContentEditable === true)) return "";
    var rootStyle = ofElement ? frame.win.getComputedStyle(root) : null;
    var rootHidden = ofElement && (!isDisplayed(root, rootStyle) || isHiddenSelf(rootStyle));
    var pieces = [];
    var room = MAX_NAME_TEXT;
    function add(node, shown, depth) {
      for (var child = node.firstChild; child && room > 0; child = child.nextSibling) {
        if (child.nodeType === 3) {
          var piece = shown ? child.nodeValue || "" : "";
          pieces.push(piece);
          room -= piece.length;
          continue;
        }
        if (child.nodeType !== 1 || depth > 256) continue;
        var tag = child.tagName.toUpperCase();
        if (TEXTLESS_TAGS[tag] || FIELD_TAGS[tag] || child.isContentEditable === true) continue;
        var style = frame.win.getComputedStyle(child);
        if (!rootHidden && !isDisplayed(child, style)) continue;
        add(child, rootHidden || !isHiddenSelf(style), depth + 1);
      }
    }
    add(root, true, 0);
    return squash(pieces.join(""));
  }

  function directText(el) {
    var parts = [];
    for (var i = 0; i < el.childNodes.length; i += 1) {
      var child = el.childNodes[i];
      if (child && child.nodeType === 3) {
        var trimmed = (child.nodeValue || "").replace(/\s+/g, " ").trim();
        if (trimmed) parts.push(trimmed);
      }
    }
    return parts.join(" ").trim();
  }

  function findInRoot(el, id) {
    var rootNode = typeof el.getRootNode === "function" ? el.getRootNode() : frame.doc;
    if (rootNode && typeof rootNode.getElementById === "function") {
      var inRoot = rootNode.getElementById(id);
      if (inRoot) return inRoot;
    }
    return typeof frame.doc.getElementById === "function" ? frame.doc.getElementById(id) : null;
  }

  // What aria-labelledby points at, or "".
  function labelledByText(el, textOf) {
    var ids = (el.getAttribute("aria-labelledby") || "").trim();
    if (!ids) return "";
    var texts = [];
    ids.split(/\s+/).forEach(function (id) {
      var ref = findInRoot(el, id);
      var text = ref ? textOf(ref) : "";
      if (text) texts.push(text);
    });
    return texts.join(" ");
  }

  function labelText(label) {
    return isInSensitiveEditor(label) ? "" : visibleText(label);
  }
  // textOf reads one label: rawText to judge a field (a hidden word also tells what it holds), labelText to name it.
  function allLabelTextsForInput(el, textOf) {
    var collected = [];
    function collect(text) {
      if (text) collected.push(text);
    }
    collect((el.getAttribute("aria-label") || "").trim());
    collect(labelledByText(el, textOf));
    if (el.labels && el.labels.length > 0) {
      collect(Array.from(el.labels, textOf).filter(Boolean).join(" "));
    }
    var elId = el.getAttribute("id");
    var rootNode = typeof el.getRootNode === "function" ? el.getRootNode() : frame.doc;
    if (elId && rootNode && typeof rootNode.querySelector === "function") {
      try {
        var escapedId = typeof CSS !== "undefined" && typeof CSS.escape === "function" ? CSS.escape(elId) : elId.replace(/["\\]/g, "\\$&");
        var forLabel = rootNode.querySelector('label[for="' + escapedId + '"]') || (rootNode !== frame.doc && typeof frame.doc.querySelector === "function" ? frame.doc.querySelector('label[for="' + escapedId + '"]') : null);
        if (forLabel) collect(textOf(forLabel));
      } catch (e) {}
    }
    if (typeof el.closest === "function") {
      var parentLabel = el.closest("label");
      if (parentLabel) collect(textOf(parentLabel));
    }
    collect((el.getAttribute("placeholder") || "").trim());
    collect((el.getAttribute("title") || "").trim());
    return collected;
  }

  function labelForInput(el) {
    var all = allLabelTextsForInput(el, labelText);
    return all.length > 0 ? all[0] : "";
  }

  // The name of an element that is no field.
  function nameOf(el, tag, role) {
    var name = labelledByText(el, labelText) || (el.getAttribute("aria-label") || "").trim();
    if (!name && tag === "IMG") name = (el.getAttribute("alt") || "").trim();
    if (!name && (role === "button" || role === "link" || role === "heading")) {
      name = visibleText(el) || (el.shadowRoot ? visibleText(el.shadowRoot) : "");
    }
    return name;
  }

  var TAG_ROLES = {
    BUTTON: "button", TEXTAREA: "textbox", IMG: "img", CANVAS: "canvas", NAV: "navigation", MAIN: "main", HEADER: "banner",
    FOOTER: "contentinfo", ASIDE: "complementary", FORM: "form", UL: "list", OL: "list", LI: "listitem", TABLE: "table",
    TR: "row", TD: "cell", TH: "columnheader", DIALOG: "dialog", ARTICLE: "article", SECTION: "region", P: "paragraph",
    IFRAME: "iframe", H1: "heading", H2: "heading", H3: "heading", H4: "heading", H5: "heading", H6: "heading"
  };
  var INPUT_ROLES = {
    checkbox: "checkbox", radio: "radio", button: "button", submit: "button", reset: "button", file: "button",
    search: "searchbox", range: "slider", number: "spinbutton"
  };
  function computeRole(el) {
    var explicit = (el.getAttribute("role") || "").trim();
    if (explicit) return explicit;
    var tag = el.tagName.toUpperCase();
    if (tag === "A" && el.hasAttribute("href")) return "link";
    if (tag === "SELECT") return el.multiple ? "listbox" : "combobox";
    if (tag === "INPUT") {
      var type = (el.getAttribute("type") || "text").toLowerCase();
      return Object.prototype.hasOwnProperty.call(INPUT_ROLES, type) ? INPUT_ROLES[type] : "textbox";
    }
    return TAG_ROLES[tag] || (el.isContentEditable ? "textbox" : "generic");
  }
  var ACTING_ROLES = /^(?:button|link|heading|img|canvas|checkbox|radio|tab|menuitem|dialog)$/;
  function isActing(el, role) {
    return ACTING_ROLES.test(role) || el.hasAttribute("onclick") || el.tabIndex >= 0;
  }
