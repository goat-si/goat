  // How a page reads as text: the line, link, list item and table cell each run of text is in. Only ids and flags go
  // along with a text: words anywhere but in text and name are not searched for secrets.
  var reading = opts.read === true;
  if (reading) {
    // A name is a line of its own in a read, so only what has no words by itself gets one.
    isRead = true;
    NAMED_BY_WORDS = /^(?:button|link|heading)$/;
    ACTING_ROLES = READ_ROLES;
  }
  var flow = {};
  var lineNow = 1;
  var flowIds = 0;
  // What stood between two texts of a line: 1 for space the page has, 2 for the edge of a box, 0 for nothing.
  var gap = 0;
  // Space right after a line break shows nowhere.
  var broke = false;
  var sentLink;
  // Bounds the answer, as it is sent: the browser connection ends at 64 MiB, and a read is searched for secrets whole.
  var charsLeft = reading ? 3000000 : 40000000;
  // The browser sends every other character as six.
  function sentSize(value) {
    return JSON.stringify(value).replace(/[^ -~]/g, "\\u0000").length;
  }
  var unsaid = [];
  // A text that is drawn here and only a name says. The host searches it for the parts of a secret and never delivers it.
  // It goes with the next row. isOnlyNamed: without that name nothing would say it.
  function addUnsaid(parentId, words, isOnlyNamed) {
    if (!words) return;
    unsaid.push([words, parentId, isOnlyNamed]);
    charsLeft -= sentSize(words);
  }
  var textCut = false;
  // Far more than is delivered of an address or a title.
  var MAX_ADDRESS = 100000;
  // Counts the texts and fields read, to tell an element that said nothing.
  var said = 0;
  function newFlowId() {
    return (flowIds += 1);
  }
  function regionOf(el, tag) {
    if (frame.depth > 0) return flow.region;
    var role = (attributeOf(el, "role") || "").trim().toLowerCase();
    if (tag === "MAIN" || role === "main") return "main";
    if (flow.region === "main" || flow.region === "live") return flow.region;
    // What speaks to the person wherever it stands on the page.
    if (tag === "DIALOG" || /^(?:alert|alertdialog|dialog|status)$/.test(role)) return "live";
    if (flow.region) return flow.region;
    if (tag === "NAV" || role === "navigation" || role === "contentinfo") return "side";
    return tag === "FOOTER" && !closestOf(el, "article, aside, main, nav, section") ? "side" : undefined;
  }
  // Many pages lay out their columns with a table.
  function isDataTable(el, tag, role) {
    if (tag !== "TABLE") return role === "table" || role === "grid" || role === "treegrid";
    if (role !== "table" || el.querySelector("table")) return false;
    return Boolean(el.querySelector("th, caption")) || (el.rows.length > 1 && el.rows[0].cells.length > 1);
  }
  function enterList(el, tag, role, next) {
    if (role === "list") next.count = tag === "OL" ? { n: el.start - 1 } : null;
    if (role !== "listitem") return;
    next.item = newFlowId();
    next.depth = (flow.depth || 0) + 1;
    next.ordinal = undefined;
    if (!flow.count) return;
    flow.count.n = tag === "LI" && el.value > 0 ? el.value : flow.count.n + 1;
    next.ordinal = flow.count.n;
  }
  function enterTable(el, tag, role, next) {
    if (isDataTable(el, tag, role)) next.table = newFlowId();
    if (!next.table) return;
    if (role === "row") {
      next.row = newFlowId();
      next.cells = { n: 0 };
    } else if (flow.row && /^(?:cell|gridcell|columnheader|rowheader)$/.test(role)) {
      next.col = flow.cells.n;
      flow.cells.n += Math.min(el.colSpan || 1, 64);
    }
  }
  // Sets the flow for what is inside an element and returns what puts it back, or null when nothing in it shows.
  function enterFlow(el) {
    var style = frame.win.getComputedStyle(el);
    if (!isDisplayed(el, style)) return null;
    var tag = tagOf(el);
    var role = computeRole(el);
    var next = Object.assign({}, flow);
    next.hidden = isHiddenSelf(style);
    next.own = newFlowId();
    next.region = regionOf(el, tag);
    if (tag === "PRE") next.pre = newFlowId();
    if (tag === "A" && typeof el.href === "string" && el.href) {
      next.href = el.href;
      next.link = newFlowId();
    }
    if (role === "heading") next.level = Number(/^H[1-6]$/.test(tag) ? tag.slice(1) : attributeOf(el, "aria-level")) || 2;
    enterList(el, tag, role, next);
    enterTable(el, tag, role, next);
    var inline = /^(?:inline|contents|ruby)/.test(style.display);
    // The items of a row stand side by side on screen.
    var boxed = !inline && !flow.flex;
    if (boxed) next.box = newFlowId();
    // The outer elements inside the box: a key and the button that copies it are often one word.
    next.inside = boxed ? [] : (flow.inside || []).concat(next.own).slice(0, 4);
    if (style.display !== "contents") next.flex = /flex|grid/.test(style.display);
    var breaks = tag === "BR" || tag === "IFRAME" || role === "heading" || role === "listitem" || !inline;
    var before = flow;
    function step() {
      if (breaks) lineNow += 1;
      broke = broke || breaks;
      gap = gap || (style.display.indexOf("inline-") === 0 ? 2 : 0);
    }
    step();
    flow = next;
    return function () {
      step();
      flow = before;
    };
  }
  function flowRecord() {
    return Object.assign({}, flow, { block: lineNow, gap: gap || undefined, href: undefined, cells: undefined, count: undefined });
  }
  // The new element for a text node, or null when it says nothing. Each comes alone and whole: only the host may join
  // or cut texts, once it has searched them for secrets.
  function readPiece(raw) {
    if (flow.hidden || !raw) return null;
    if (!flow.pre && !raw.trim()) {
      if (!broke) gap = 1;
      return null;
    }
    var piece = { role: "text", text: raw, flow: flowRecord() };
    gap = 0;
    broke = false;
    // The host gives it to the other texts of the link.
    if (flow.href && frame.id + flow.link !== sentLink) piece.href = flow.href.slice(0, MAX_ADDRESS);
    sentLink = frame.id + flow.link;
    if (flow.level) piece.level = flow.level;
    if (raw.trim()) said += 1;
    return piece;
  }
  function readField(entry) {
    entry.flow = flowRecord();
    gap = 0;
    broke = false;
    said += 1;
  }
