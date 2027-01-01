  // Shared scope of observe.js, joined in direct_cdp/scripts.rs.
  // The document being walked. observe.js sets it before the walk and at every frame it enters.
  var frame;
  // Gives an element or a text its id. observe.js sets it.
  var idOf;

  // Nothing under such an element shows.
  function isDisplayed(el, style) {
    return Boolean(style) && style.display !== "none" && !hasAttribute(el, "hidden");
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
    var type = tag === "INPUT" ? (attributeOf(el, "type") || "text").toLowerCase() : "";
    if (type === "file" || type === "checkbox" || type === "radio") return true;
    var box = boxOf(el);
    if (style.pointerEvents !== "none" && box.width >= 1 && box.height >= 1) return true;
    var labels = el.labels || [];
    for (var i = 0; i < labels.length; i += 1) {
      var labelStyle = frame.win.getComputedStyle(labels[i]);
      var labelBox = boxOf(labels[i]);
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
  // Whether a page draws the text of this style as dots.
  function isDotted(style) {
    var security = String(style.getPropertyValue("-webkit-text-security") || "").trim().toLowerCase();
    return security !== "" && security !== "none";
  }
  // The words of a text node as they show. A text in a slot looks as the slot does.
  function shownWords(node) {
    var words = node.nodeValue || "";
    var around = flatParent(node);
    var drawn = around && nodeTypeOf(around) === 1 ? around : around && around.host;
    return drawn ? drawnWords(words, drawn, tagOf(drawn) === "DETAILS" ? "::details-content" : null) : words;
  }
  function drawnWords(words, el, part) {
    return words.trim() && isDotted(frame.win.getComputedStyle(el, part || null)) ? "••••••••" : words;
  }
  // A name joins its texts without a space, and a secret of a few letters is only known where it stands alone. The host
  // looks at each short text between two marks and takes the marks out (keep_short_texts_apart in redact_observe.rs).
  var MARK = "\uFDD0";
  function marked(words) {
    var short = squash(unmarked(words));
    if (!short || short.length > 3) return words;
    return (/^\s/.test(words) ? " " : "") + MARK + short + MARK + (/\s$/.test(words) ? " " : "");
  }
  function unmarked(text) {
    return text.split(MARK).join("");
  }
  function rawText(node) {
    return squash(node.textContent);
  }
  // Whether node is part of what a sensitive editor holds. Its parts that cannot be edited count too.
  function isInSensitiveEditor(node) {
    for (var up = parentElementOf(node); up; up = parentElementOf(up)) {
      if (up.isContentEditable !== true) continue;
      var info = fieldInfo(up, frame.win.getComputedStyle(up));
      if (info && info.sensitive) return true;
    }
    return false;
  }
  // The text a person sees in root, without what its fields hold. A label that is hidden as a whole still names what
  // points at it, so everything in a hidden root counts.
  function visibleText(root) {
    var ofElement = nodeTypeOf(root) === 1;
    if (ofElement && (FIELD_TAGS[tagOf(root)] || root.isContentEditable === true)) return "";
    var rootStyle = ofElement ? frame.win.getComputedStyle(root) : null;
    var rootHidden = ofElement && (!isDisplayed(root, rootStyle) || isHiddenSelf(rootStyle));
    var pieces = [];
    var room = MAX_NAME_TEXT;
    function add(node, shown, depth) {
      for (var child = firstChildOf(node); child && room > 0; child = nextSiblingOf(child)) {
        if (nodeTypeOf(child) === 3) {
          var piece = shown ? marked(shownWords(child)) : "";
          pieces.push(piece);
          room -= piece.length;
          continue;
        }
        if (nodeTypeOf(child) !== 1 || depth > 256) continue;
        var tag = tagOf(child);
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
    var children = childNodesOf(el);
    for (var i = 0; i < children.length; i += 1) {
      var child = children[i];
      if (child && nodeTypeOf(child) === 3) {
        var trimmed = shownWords(child).replace(/\s+/g, " ").trim();
        if (trimmed) parts.push(trimmed);
      }
    }
    return parts.join(" ").trim();
  }

  function findInRoot(el, id) {
    var rootNode = rootNodeOf(el);
    return byId(rootNode, id) || byId(frame.doc, id);
  }

  // What aria-labelledby points at, or "".
  function labelledByText(el, textOf) {
    var ids = (attributeOf(el, "aria-labelledby") || "").trim();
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
    collect((attributeOf(el, "aria-label") || "").trim());
    collect(labelledByText(el, textOf));
    if (el.labels && el.labels.length > 0) {
      collect(Array.from(el.labels, textOf).filter(Boolean).join(" "));
    }
    var elId = attributeOf(el, "id");
    var rootNode = rootNodeOf(el);
    if (elId) {
      try {
        var escapedId = typeof CSS !== "undefined" && typeof CSS.escape === "function" ? CSS.escape(elId) : elId.replace(/["\\]/g, "\\$&");
        var labelSelector = 'label[for="' + escapedId + '"]';
        var forLabel = queryIn(rootNode, labelSelector) || queryIn(frame.doc, labelSelector);
        if (forLabel) collect(textOf(forLabel));
      } catch (e) {}
    }
    var parentLabel = closestOf(el, "label");
    if (parentLabel) collect(textOf(parentLabel));
    collect((attributeOf(el, "placeholder") || "").trim());
    collect((attributeOf(el, "title") || "").trim());
    return collected;
  }

  function labelForInput(el) {
    var all = allLabelTextsForInput(el, labelText);
    return all.length > 0 ? all[0] : "";
  }

  // The name of an element that is no field.
  function nameOf(el, tag, role) {
    var name = labelledByText(el, labelText) || (attributeOf(el, "aria-label") || "").trim();
    if (!name && tag === "IMG") name = drawnWords(attributeOf(el, "alt") || "", el).trim();
    if (!name && (role === "button" || role === "link" || role === "heading")) {
      name = visibleText(el) || (shadowRootOf(el) ? visibleText(shadowRootOf(el)) : "");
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
    var explicit = (attributeOf(el, "role") || "").trim();
    if (explicit) return explicit;
    var tag = tagOf(el);
    if (tag === "A" && hasAttribute(el, "href")) return "link";
    if (tag === "SELECT") return el.multiple ? "listbox" : "combobox";
    if (tag === "INPUT") {
      var type = (attributeOf(el, "type") || "text").toLowerCase();
      return Object.prototype.hasOwnProperty.call(INPUT_ROLES, type) ? INPUT_ROLES[type] : "textbox";
    }
    return TAG_ROLES[tag] || (el.isContentEditable ? "textbox" : "generic");
  }
  var ACTING_ROLES = /^(?:button|link|heading|img|canvas|checkbox|radio|tab|menuitem|dialog)$/;
  function isActing(el, role) {
    return ACTING_ROLES.test(role) || hasAttribute(el, "onclick") || el.tabIndex >= 0;
  }

  // What follows makes the row of a control say more than its own texts. It goes along as "better": the host masks the rows
  // as they are, and only then adds a name, and only of texts that it delivered (add_names in redact_observe.rs).
  var assignedTo = method(HTMLSlotElement.prototype, "assignedNodes");
  // What is drawn in a node: the open shadow tree of a host, and what a slot is given.
  function drawnIn(node) {
    var shadow = nodeTypeOf(node) === 1 ? shadowRootOf(node) : null;
    var given = nodeTypeOf(node) === 1 && tagOf(node) === "SLOT" ? assignedTo(node, { flatten: true }) : [];
    return given.length > 0 ? given : childNodesOf(shadow || node);
  }
  // The texts that show in an element, each with the id of the row that says it, or null when they are too many.
  function shownPieces(root) {
    var pieces = [];
    var left = 2000;
    function add(node, depth) {
      var children = drawnIn(node);
      for (var i = 0; i < children.length && pieces.length < 64 && left > 0; i += 1) {
        left -= 1;
        var child = children[i];
        var type = nodeTypeOf(child);
        // A text in a slot has a row of its own.
        if (type === 3) pieces.push([shownWords(child), idOf(nodeTypeOf(node) === 1 && tagOf(node) === "SLOT" ? child : node)]);
        if (type !== 1 || depth > 64 || TEXTLESS_TAGS[tagOf(child)] || FIELD_TAGS[tagOf(child)] || child.isContentEditable === true) continue;
        var style = frame.win.getComputedStyle(child);
        if (isDisplayed(child, style) && !isHiddenSelf(style) && !isTransparent(style)) add(child, depth + 1);
      }
    }
    add(root, 0);
    return pieces.length < 64 && left > 0 ? pieces : null;
  }
  var NAMED_BY_WORDS = /^(?:button|link|heading|option|tab|menuitem(?:checkbox|radio)?|switch|checkbox|radio)$/;
  // What a button made of an input says. The browser fills in the usual words.
  function buttonWords(el) {
    var type = (attributeOf(el, "type") || "").toLowerCase();
    var words = type === "image" ? attributeOf(el, "alt") : safeReadFieldValue(el, "INPUT");
    var usual = { submit: "Submit", image: "Submit", reset: "Reset" };
    return drawnWords(words || "", el).trim() || (Object.prototype.hasOwnProperty.call(usual, type) ? usual[type] : "");
  }
  function titleOf(svg) {
    for (var child = firstChildOf(svg); child; child = nextSiblingOf(child)) {
      if (nodeTypeOf(child) === 1 && tagOf(child) === "TITLE") return child;
    }
    return null;
  }
  function says(pieces) {
    return Boolean(pieces) && pieces.some(function (piece) { return piece[0].trim() !== ""; });
  }
  // The name of an element whose row has none: words are texts of the page, given is from an attribute.
  function betterName(el, tag, role) {
    var ids = (attributeOf(el, "aria-labelledby") || "").trim();
    var labels = ids ? ids.split(/\s+/).slice(0, 16).map(function (id) { return findInRoot(el, id); }).filter(Boolean) : [];
    if (labels.some(isInSensitiveEditor)) return {};
    var words = labels.reduce(function (all, label) {
      var pieces = shownPieces(label);
      return all && pieces && all.concat([[" ", 0]], pieces);
    }, []);
    // A page can point at any of its texts, in any order.
    if (labels.length > 0) return says(words) ? { words: words, given: words.map(function (piece) { return piece[0]; }).join("") } : {};
    var given = (attributeOf(el, "aria-label") || "").trim();
    if (given) return { given: unmarked(given) };
    var titled = tag === "SVG" ? titleOf(el) : NAMED_BY_WORDS.test(role) ? el : null;
    words = titled && shownPieces(titled);
    if (says(words)) return { words: words };
    return { given: unmarked((role === "button" && tag === "INPUT" && buttonWords(el)) || attributeOf(el, "title") || "").trim() };
  }

  // How many elements the search for hidden controls may look at in all.
  var searchLeft = 40000;
  var ACTS = /^(?:button|link|checkbox|radio|switch|tab|menuitem(?:checkbox|radio)?|option|combobox|listbox|slider|spinbutton|textbox|searchbox)$/;
  function acts(el) {
    var tag = tagOf(el);
    // What a component keeps closed cannot be looked at.
    if (/^(?:LABEL|IFRAME|OBJECT|EMBED)$/.test(tag) || (tag.indexOf("-") > 0 && !shadowRootOf(el))) return true;
    return Boolean(FIELD_TAGS[tag]) || ACTS.test(computeRole(el)) || hasAttribute(el, "onclick") || el.tabIndex >= 0;
  }
  // Whether a label holds something to use besides its own control, or too much to tell.
  function othersIn(label, control) {
    var left = [label];
    for (var count = 0; left.length > 0; count += 1) {
      var el = left.pop();
      searchLeft -= 1;
      if (count > 400 || searchLeft < 0 || (el !== control && el !== label && acts(el))) return true;
      var inside = drawnIn(el);
      if (inside.length > 400) return true;
      for (var i = 0; i < inside.length; i += 1) if (nodeTypeOf(inside[i]) === 1) left.push(inside[i]);
    }
    return false;
  }
  var controlOf = native(HTMLLabelElement.prototype, "control");
  // The upload, checkbox or radio button that a page hides and lets people use through this label.
  function hiddenControl(label) {
    var control = tagOf(label) === "LABEL" ? controlOf(label) : null;
    if (!control || tagOf(control) !== "INPUT") return null;
    if (!/^(?:file|checkbox|radio)$/.test((attributeOf(control, "type") || "").toLowerCase())) return null;
    return control.checkVisibility({ visibilityProperty: true }) || othersIn(label, control) ? null : control;
  }
  // What the row of a label says when it stands for a control that the page hides, or null.
  function betterLabel(label) {
    var control = hiddenControl(label);
    var info = control && fieldInfo(control, frame.win.getComputedStyle(control));
    if (!info || info.sensitive) return null;
    var words = shownPieces(label);
    var better = says(words) ? { words: words } : betterName(control, "INPUT", "");
    if (!better.words && !better.given && info.field.kind === "file") better = { given: "Choose File" };
    better.role = computeRole(control);
    better.field = info.field;
    better.states = [].concat(control.checked === true ? "checked" : [], matches(control, ":disabled") ? "disabled" : []);
    return better;
  }
  // What the row of an element can say besides its own texts, or null. name is the one it has.
  function betterRow(el, tag, role, isField, name) {
    if (tag === "LABEL") return betterLabel(el);
    var first = role.toLowerCase().split(/\s+/)[0];
    var isImage = tag === "INPUT" && /^image$/i.test(attributeOf(el, "type") || "");
    if (isField && !isImage) return first === "generic" && el.isContentEditable === true ? { role: "textbox" } : null;
    if (tag === "SVG" && first === "generic" && titleOf(el)) first = "img";
    if (isImage) first = "button";
    var acts = ACTS.test(first) || /^(?:heading|img)$/.test(first) || el.tabIndex >= 0;
    var better = acts && !name ? betterName(el, tag, first) : {};
    if (first !== role) better.role = first;
    return better.role || better.given || better.words ? better : null;
  }
  // Buttons and links that show a hand, and what is in them.
  var pointerElements = new WeakSet();
  // The hand over an element shows over everything in it. What a button or a link says holds the words of all that.
  function showsHand(el, style, role) {
    if (style.cursor !== "pointer") return false;
    var isOuter = !pointerElements.has(flatParent(el));
    if (!isOuter || NAMED_BY_WORDS.test(role)) pointerElements.add(el);
    return isOuter;
  }
