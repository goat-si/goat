(function (opts) {
  const options = opts && typeof opts === "object" ? opts : {};
  const action = typeof options.action === "string" ? options.action : "acquire";
  const STATE_KEY = "__goat2_sensitive_blank__";
  const DATA_ATTR = "data-goat2-sensitive-blank";
  const BRIGHTNESS_ZERO_RE = /\bbrightness\(\s*0(?:\.0+)?%?\s*\)/i;
  const SENSITIVE_SELECTORS = [
    '[data-sensitive]:not([data-sensitive="false" i])',
    'input[type="password" i]',
    '[autocomplete~="current-password" i]',
    '[autocomplete~="new-password" i]',
    '[autocomplete~="one-time-code" i]',
    '[autocomplete~="cc-number" i]',
    '[autocomplete~="cc-csc" i]',
    '[autocomplete~="cc-exp" i]',
    '[autocomplete~="cc-exp-month" i]',
    '[autocomplete~="cc-exp-year" i]',
  ];
  const HOST_SELECTORS = [
    ':host([data-sensitive]:not([data-sensitive="false" i]))',
    ':host([autocomplete~="current-password" i])',
    ':host([autocomplete~="new-password" i])',
    ':host([autocomplete~="one-time-code" i])',
    ':host([autocomplete~="cc-number" i])',
    ':host([autocomplete~="cc-csc" i])',
    ':host([autocomplete~="cc-exp" i])',
    ':host([autocomplete~="cc-exp-month" i])',
    ':host([autocomplete~="cc-exp-year" i])',
  ];
  const SELF_QUERY = SENSITIVE_SELECTORS.join(", ");
  const SELF_DECL = [
    "filter: brightness(0) !important;",
    "background: #000 !important;",
    "background-color: #000 !important;",
    "background-image: none !important;",
    "color: transparent !important;",
    "-webkit-text-fill-color: transparent !important;",
    "caret-color: transparent !important;",
    "text-shadow: none !important;",
    "-webkit-text-stroke-color: transparent !important;",
    "-webkit-text-stroke-width: 0 !important;",
    "mix-blend-mode: normal !important;",
    "backdrop-filter: none !important;",
    "transition: none !important;",
    "animation: none !important;",
    "forced-color-adjust: none !important;",
  ].join(" ");
  const INNER_DECL = [
    "visibility: hidden !important;",
    "color: transparent !important;",
    "-webkit-text-fill-color: transparent !important;",
    "text-shadow: none !important;",
    "transition: none !important;",
    "animation: none !important;",
  ].join(" ");

  function buildCss(isShadowRoot) {
    const innerSelectors = [];
    for (const sel of SENSITIVE_SELECTORS) {
      innerSelectors.push(
        sel + " *",
        sel + "::before",
        sel + "::after",
        sel + "::placeholder",
        sel + "::selection",
      );
    }
    const rules = [
      SELF_QUERY + " { " + SELF_DECL + " }",
      innerSelectors.join(", ") + " { " + INNER_DECL + " }",
    ];
    if (isShadowRoot) {
      const hostInner = [];
      for (const hostSel of HOST_SELECTORS) {
        hostInner.push(hostSel + " *", hostSel + "::before", hostSel + "::after");
      }
      rules.push(
        HOST_SELECTORS.join(", ") + " { " + SELF_DECL + " }",
        hostInner.join(", ") + " { " + INNER_DECL + " }",
      );
    }
    return rules.join("\n");
  }

  const DOC_CSS = buildCss(false);
  const SHADOW_CSS = buildCss(true);

  function nowEpochMs() {
    const perf = typeof performance !== "undefined" ? performance : null;
    const perfMs =
      perf && Number.isFinite(perf.timeOrigin) && typeof perf.now === "function"
        ? perf.timeOrigin + perf.now()
        : 0;
    const dateMs = Date.now();
    return Math.max(perfMs, dateMs);
  }

  function currentTimeOrigin() {
    const perf = typeof performance !== "undefined" ? performance : null;
    return perf && Number.isFinite(perf.timeOrigin) ? perf.timeOrigin : null;
  }

  function clampNumber(value, fallback, min, max) {
    if (typeof value !== "number" || !Number.isFinite(value)) return fallback;
    return Math.max(min, Math.min(max, Math.round(value)));
  }

  function getState() {
    let state = globalThis[STATE_KEY];
    if (!state || typeof state !== "object") {
      state = {
        holds: new Map(),
        roots: new Map(),
        docSheets: new Map(),
        shadowSheets: new Map(),
      };
      globalThis[STATE_KEY] = state;
    }
    return state;
  }

  function ownerDocumentOf(root) {
    if (!root) return null;
    return root.nodeType === 9 ? root : root.ownerDocument || null;
  }

  function windowOf(doc) {
    return (doc && doc.defaultView) || (typeof window !== "undefined" ? window : globalThis);
  }

  function collectRoots(startDoc) {
    const visitedDocs = new Set();
    const visitedRoots = new Set();
    const entries = [];
    let shadowRootCount = 0;
    let sameOriginFrameCount = 0;

    function visit(root, doc, isShadow) {
      if (!root || !doc || visitedRoots.has(root)) return;
      visitedRoots.add(root);
      entries.push({ root, doc, isShadow });
      if (isShadow) shadowRootCount += 1;
      let nodes;
      try {
        nodes = root.querySelectorAll ? root.querySelectorAll("*") : [];
      } catch (_) {
        nodes = [];
      }
      for (const el of nodes) {
        try {
          if (el && el.shadowRoot) {
            visit(el.shadowRoot, doc, true);
          }
        } catch (_) {}
        const tag = el && typeof el.tagName === "string" ? el.tagName.toUpperCase() : "";
        if (tag === "IFRAME" || tag === "FRAME") {
          let childDoc = null;
          try {
            childDoc = el.contentDocument;
            if (childDoc) void childDoc.documentElement;
          } catch (_) {
            childDoc = null;
          }
          if (childDoc && !visitedDocs.has(childDoc)) {
            visitedDocs.add(childDoc);
            sameOriginFrameCount += 1;
            visit(childDoc, childDoc, false);
          }
        }
      }
    }

    if (startDoc) {
      visitedDocs.add(startDoc);
      visit(startDoc, startDoc, false);
    }
    return { entries, shadowRootCount, sameOriginFrameCount };
  }

  function sheetHasRules(sheet) {
    if (!sheet) return false;
    try {
      return Boolean(sheet.cssRules && sheet.cssRules.length > 0);
    } catch (_) {
      return false;
    }
  }

  function tryInjectStyle(root, doc, css) {
    let styleEl = null;
    try {
      const container =
        root.nodeType === 9 ? doc.head || doc.documentElement : root;
      if (!container || typeof doc.createElement !== "function") return null;
      styleEl = doc.createElement("style");
      styleEl.setAttribute(DATA_ATTR, "1");
      styleEl.textContent = css;
      container.appendChild(styleEl);
      if (sheetHasRules(styleEl.sheet)) {
        return { mode: "style", styleEl, sheet: null };
      }
    } catch (_) {}
    if (styleEl && styleEl.parentNode) {
      try {
        styleEl.parentNode.removeChild(styleEl);
      } catch (_) {}
    }
    return null;
  }

  function getOrCreateAdoptedSheet(state, doc, isShadow, css) {
    const cache = isShadow ? state.shadowSheets : state.docSheets;
    const cached = cache.get(doc);
    if (cached && sheetHasRules(cached)) return cached;
    const win = windowOf(doc);
    const SheetCtor = win && typeof win.CSSStyleSheet === "function" ? win.CSSStyleSheet : null;
    if (!SheetCtor) return null;
    try {
      const sheet = new SheetCtor();
      if (typeof sheet.replaceSync !== "function") return null;
      sheet.replaceSync(css);
      if (!sheetHasRules(sheet)) return null;
      cache.set(doc, sheet);
      return sheet;
    } catch (_) {
      return null;
    }
  }

  function tryInjectAdopted(state, root, doc, isShadow, css) {
    if (!root || !("adoptedStyleSheets" in root)) return null;
    const sheet = getOrCreateAdoptedSheet(state, doc, isShadow, css);
    if (!sheet) return null;
    try {
      const current = Array.from(root.adoptedStyleSheets || []);
      if (!current.includes(sheet)) {
        root.adoptedStyleSheets = current.concat([sheet]);
      }
      const after = Array.from(root.adoptedStyleSheets || []);
      if (after.includes(sheet)) {
        return { mode: "adopted", styleEl: null, sheet };
      }
    } catch (_) {}
    return null;
  }

  function isRecordActive(root, record) {
    if (!record) return false;
    if (record.mode === "adopted") {
      try {
        return (
          sheetHasRules(record.sheet) &&
          Array.from(root.adoptedStyleSheets || []).includes(record.sheet)
        );
      } catch (_) {
        return false;
      }
    }
    if (record.mode === "style") {
      try {
        return Boolean(
          record.styleEl &&
            record.styleEl.isConnected !== false &&
            sheetHasRules(record.styleEl.sheet),
        );
      } catch (_) {
        return false;
      }
    }
    return false;
  }

  function removeRecord(root, record) {
    if (!record) return;
    if (record.mode === "adopted" && record.sheet) {
      try {
        const current = Array.from(root.adoptedStyleSheets || []);
        if (current.includes(record.sheet)) {
          root.adoptedStyleSheets = current.filter((item) => item !== record.sheet);
        }
      } catch (_) {}
    }
    if (record.styleEl && record.styleEl.parentNode) {
      try {
        record.styleEl.parentNode.removeChild(record.styleEl);
      } catch (_) {}
    }
  }

  function injectRoot(state, root, doc, isShadow, preferStyle) {
    const existing = state.roots.get(root);
    if (existing && isRecordActive(root, existing)) return existing;
    if (existing) {
      removeRecord(root, existing);
      state.roots.delete(root);
    }
    const css = isShadow ? SHADOW_CSS : DOC_CSS;
    const record = preferStyle
      ? tryInjectStyle(root, doc, css) || tryInjectAdopted(state, root, doc, isShadow, css)
      : tryInjectAdopted(state, root, doc, isShadow, css) || tryInjectStyle(root, doc, css);
    if (record) {
      state.roots.set(root, record);
    }
    return record;
  }

  function unroll(state) {
    for (const [root, record] of state.roots.entries()) {
      removeRecord(root, record);
    }
    state.roots.clear();
    state.docSheets.clear();
    state.shadowSheets.clear();
    for (const hold of state.holds.values()) {
      if (hold && hold.timerId !== null) {
        try {
          clearTimeout(hold.timerId);
        } catch (_) {}
      }
    }
    state.holds.clear();
  }

  function parseAlpha(color) {
    if (typeof color !== "string") return null;
    const normalized = color.trim().toLowerCase();
    if (normalized === "transparent") return 0;
    const rgbaMatch = /^rgba?\(\s*[^,/\s]+(?:\s*,\s*|\s+)[^,/\s]+(?:\s*,\s*|\s+)[^,/\s]+(?:\s*(?:,|\/)\s*([\d.]+%?))?\s*\)$/.exec(
      normalized,
    );
    if (!rgbaMatch) return null;
    if (rgbaMatch[1] === undefined) return 1;
    const raw = rgbaMatch[1];
    const value = raw.endsWith("%") ? parseFloat(raw) / 100 : parseFloat(raw);
    return Number.isFinite(value) ? value : null;
  }

  function isElementBlanked(el, doc) {
    const win = windowOf(doc);
    if (!win || typeof win.getComputedStyle !== "function") return false;
    let cs;
    try {
      cs = win.getComputedStyle(el);
    } catch (_) {
      return false;
    }
    if (!cs) return false;
    const filter = String(cs.filter || "");
    if (!BRIGHTNESS_ZERO_RE.test(filter)) return false;
    const bgAlpha = parseAlpha(cs.backgroundColor);
    if (bgAlpha !== null && bgAlpha >= 0.99) return true;
    const colorAlpha = parseAlpha(cs.color);
    const fillRaw =
      typeof cs.getPropertyValue === "function"
        ? cs.getPropertyValue("-webkit-text-fill-color")
        : cs.webkitTextFillColor;
    const fillAlpha = fillRaw ? parseAlpha(fillRaw) : colorAlpha;
    return colorAlpha === 0 && (fillAlpha === null || fillAlpha === 0);
  }

  function verifyRoots(state, entries) {
    let matchedCount = 0;
    const modes = new Set();
    for (const entry of entries) {
      const record = state.roots.get(entry.root);
      if (!record || !isRecordActive(entry.root, record)) {
        return { ok: false, reason: "stylesheet_missing", matchedCount };
      }
      modes.add(record.mode);
      let matched = [];
      try {
        matched = entry.root.querySelectorAll ? Array.from(entry.root.querySelectorAll(SELF_QUERY)) : [];
      } catch (_) {
        return { ok: false, reason: "query_failed", matchedCount };
      }
      for (const el of matched) {
        matchedCount += 1;
        if (!isElementBlanked(el, entry.doc)) {
          return { ok: false, reason: "computed_filter_not_blanked", matchedCount };
        }
      }
      if (entry.isShadow && entry.root.host) {
        let hostMatches = false;
        try {
          hostMatches = Boolean(
            typeof entry.root.host.matches === "function" &&
              entry.root.host.matches(SELF_QUERY),
          );
        } catch (_) {
          hostMatches = false;
        }
        if (hostMatches) {
          matchedCount += 1;
          const hostDoc = ownerDocumentOf(entry.root) || entry.doc;
          if (!isElementBlanked(entry.root.host, hostDoc)) {
            return { ok: false, reason: "host_filter_not_blanked", matchedCount };
          }
        }
      }
    }
    return { ok: true, matchedCount, injectionModes: Array.from(modes) };
  }

  function awaitPaintSettle(timeoutMs, allowHidden) {
    const doc = typeof document !== "undefined" ? document : null;
    const forceLayout = () => {
      try {
        if (doc && doc.documentElement && typeof doc.documentElement.getBoundingClientRect === "function") {
          void doc.documentElement.getBoundingClientRect();
        }
      } catch (_) {}
    };
    if (allowHidden && doc && doc.visibilityState === "hidden") {
      forceLayout();
      return Promise.resolve({ settled: true, hidden: true, paintedTimestamp: nowEpochMs() });
    }
    if (typeof requestAnimationFrame !== "function") {
      return Promise.resolve({ settled: true, hidden: false, paintedTimestamp: nowEpochMs() });
    }
    return new Promise((resolve) => {
      let done = false;
      let raf1 = 0;
      let raf2 = 0;
      const onVis = () => {
        if (allowHidden && doc && doc.visibilityState === "hidden") {
          forceLayout();
          finish({ settled: true, hidden: true, paintedTimestamp: nowEpochMs() });
        }
      };
      const finish = (result) => {
        if (done) return;
        done = true;
        clearTimeout(timer);
        if (doc && typeof doc.removeEventListener === "function") {
          try {
            doc.removeEventListener("visibilitychange", onVis);
          } catch (_) {}
        }
        if (typeof cancelAnimationFrame === "function") {
          if (raf1) cancelAnimationFrame(raf1);
          if (raf2) cancelAnimationFrame(raf2);
        }
        resolve(result);
      };
      if (allowHidden && doc && typeof doc.addEventListener === "function") {
        try {
          doc.addEventListener("visibilitychange", onVis);
        } catch (_) {}
      }
      const timer = setTimeout(() => {
        if (allowHidden && doc && doc.visibilityState === "hidden") {
          forceLayout();
          finish({ settled: true, hidden: true, paintedTimestamp: nowEpochMs() });
          return;
        }
        finish({ settled: false, reason: "paint_settle_timeout" });
      }, timeoutMs);
      raf1 = requestAnimationFrame(() => {
        raf1 = 0;
        raf2 = requestAnimationFrame(() => {
          raf2 = 0;
          finish({ settled: true, hidden: false, paintedTimestamp: nowEpochMs() });
        });
      });
    });
  }

  function releaseHold(state, holdId) {
    const existing = state.holds.get(holdId);
    if (existing) {
      if (existing.timerId !== null) {
        try {
          clearTimeout(existing.timerId);
        } catch (_) {}
      }
      state.holds.delete(holdId);
    }
    let unrolled = false;
    if (state.holds.size === 0) {
      unroll(state);
      unrolled = true;
    }
    return { ok: true, holdCount: state.holds.size, unrolled };
  }

  const state = getState();
  const holdId =
    typeof options.holdId === "string" && options.holdId.length > 0 ? options.holdId : "default";

  if (action === "release") {
    return releaseHold(state, holdId);
  }

  if (action === "verify") {
    const timeOrigin = currentTimeOrigin();
    if (!state.holds.has(holdId)) {
      return { ok: false, reason: "hold_missing", timeOrigin, holdCount: state.holds.size };
    }
    if (
      typeof options.expectedTimeOrigin === "number" &&
      Number.isFinite(options.expectedTimeOrigin) &&
      timeOrigin !== options.expectedTimeOrigin
    ) {
      return { ok: false, reason: "time_origin_changed", timeOrigin, holdCount: state.holds.size };
    }
    const walked = collectRoots(typeof document !== "undefined" ? document : null);
    if (walked.entries.length === 0) {
      return { ok: false, reason: "document_missing", timeOrigin, holdCount: state.holds.size };
    }
    const checked = verifyRoots(state, walked.entries);
    if (!checked.ok) {
      return {
        ok: false,
        reason: checked.reason,
        timeOrigin,
        holdCount: state.holds.size,
        matchedCount: checked.matchedCount,
      };
    }
    return {
      ok: true,
      timeOrigin,
      holdCount: state.holds.size,
      matchedCount: checked.matchedCount,
      rootCount: walked.entries.length,
      shadowRootCount: walked.shadowRootCount,
      sameOriginFrameCount: walked.sameOriginFrameCount,
      injectionModes: checked.injectionModes,
    };
  }

  if (action !== "acquire") {
    return { ok: false, reason: "unsupported_action" };
  }

  const startOrigin = currentTimeOrigin();
  const leaseMs = clampNumber(options.leaseMs, 10000, 100, 30000);
  const settleTimeoutMs = clampNumber(options.settleTimeoutMs, 1000, 50, 5000);
  const allowHiddenSettle = options.allowHiddenSettle === true;
  const skipSettle = options.skipSettle === true;
  const preferStyle = options.preferStyle === true;

  const walked = collectRoots(typeof document !== "undefined" ? document : null);
  if (walked.entries.length === 0) {
    return { ok: false, reason: "document_missing", timeOrigin: startOrigin };
  }

  const prevHold = state.holds.get(holdId);
  if (prevHold && prevHold.timerId !== null) {
    try {
      clearTimeout(prevHold.timerId);
    } catch (_) {}
  }
  const timerId = setTimeout(() => {
    releaseHold(state, holdId);
  }, leaseMs);
  state.holds.set(holdId, { expiresAt: Date.now() + leaseMs, timerId });

  for (const entry of walked.entries) {
    const injected = injectRoot(state, entry.root, entry.doc, entry.isShadow, preferStyle);
    if (!injected) {
      releaseHold(state, holdId);
      return { ok: false, reason: "stylesheet_injection_failed", timeOrigin: startOrigin };
    }
  }

  const preCheck = verifyRoots(state, walked.entries);
  if (!preCheck.ok) {
    releaseHold(state, holdId);
    return {
      ok: false,
      reason: preCheck.reason,
      timeOrigin: startOrigin,
      matchedCount: preCheck.matchedCount,
    };
  }

  const finalize = (settle) => {
    if (!settle || !settle.settled) {
      releaseHold(state, holdId);
      return {
        ok: false,
        reason: (settle && settle.reason) || "paint_settle_timeout",
        timeOrigin: currentTimeOrigin(),
      };
    }
    const afterOrigin = currentTimeOrigin();
    if (startOrigin !== null && afterOrigin !== startOrigin) {
      releaseHold(state, holdId);
      return { ok: false, reason: "time_origin_changed", timeOrigin: afterOrigin };
    }
    const walkedAfter = collectRoots(typeof document !== "undefined" ? document : null);
    for (const entry of walkedAfter.entries) {
      if (!state.roots.has(entry.root)) {
        releaseHold(state, holdId);
        return { ok: false, reason: "root_added_during_settle", timeOrigin: afterOrigin };
      }
    }
    const postCheck = verifyRoots(state, walkedAfter.entries);
    if (!postCheck.ok) {
      releaseHold(state, holdId);
      return {
        ok: false,
        reason: postCheck.reason,
        timeOrigin: afterOrigin,
        matchedCount: postCheck.matchedCount,
      };
    }
    return {
      ok: true,
      holdId,
      holdCount: state.holds.size,
      timeOrigin: afterOrigin,
      paintedTimestamp: settle.paintedTimestamp,
      hidden: settle.hidden === true,
      matchedCount: postCheck.matchedCount,
      rootCount: walkedAfter.entries.length,
      shadowRootCount: walkedAfter.shadowRootCount,
      sameOriginFrameCount: walkedAfter.sameOriginFrameCount,
      injectionModes: postCheck.injectionModes,
    };
  };

  if (skipSettle) {
    return finalize({ settled: true, hidden: false, paintedTimestamp: nowEpochMs() });
  }
  return awaitPaintSettle(settleTimeoutMs, allowHiddenSettle).then(finalize);
})
