// Isolated-world pre-paint visual secret-field blanking helper serialized into captureRedactionPage.
// Targets [data-sensitive], password inputs, and credential/payment autocomplete tokens with CSP fallback
// to root.adoptedStyleSheets, ref-counted overlapping holds, leaseMs auto-expiry, and computed-filter verification.

export interface PrePaintBlankHandle {
  readonly applyToRoot: (root: Document | ShadowRoot) => boolean;
  readonly verify: (roots: ReadonlySet<Document | ShadowRoot>) => boolean;
  readonly release: () => void;
}

export type PrePaintBlankFactory = (holdId: string, leaseMs?: number) => PrePaintBlankHandle;

export function capturePrePaintBlank(holdId: string, leaseMs = 10_000): PrePaintBlankHandle {
  const STATE_KEY = "__goat2_desktop_prepaint_blank__";
  const DATA_ATTR = "data-goat2-prepaint-blank";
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

  const buildCss = (isShadow: boolean): string => {
    const inner: string[] = [];
    for (const sel of SENSITIVE_SELECTORS) {
      inner.push(sel + " *", sel + "::before", sel + "::after", sel + "::placeholder", sel + "::selection");
    }
    const rules = [SELF_QUERY + " { " + SELF_DECL + " }", inner.join(", ") + " { " + INNER_DECL + " }"];
    if (isShadow) {
      const hostInner: string[] = [];
      for (const sel of HOST_SELECTORS) hostInner.push(sel + " *", sel + "::before", sel + "::after");
      rules.push(HOST_SELECTORS.join(", ") + " { " + SELF_DECL + " }", hostInner.join(", ") + " { " + INNER_DECL + " }");
    }
    return rules.join("\n");
  };
  const DOC_CSS = buildCss(false);
  const SHADOW_CSS = buildCss(true);

  type RootRecord = { readonly mode: "adopted" | "style"; readonly sheet: CSSStyleSheet | null; readonly styleEl: HTMLStyleElement | null };
  type BlankState = {
    readonly holds: Map<string, ReturnType<typeof setTimeout> | null>;
    readonly roots: Map<Document | ShadowRoot, RootRecord>;
    readonly docSheets: Map<Document, CSSStyleSheet>;
    readonly shadowSheets: Map<Document, CSSStyleSheet>;
  };

  const scope = globalThis as unknown as Record<string, unknown>;
  let state = scope[STATE_KEY] as BlankState | undefined;
  if (!state) {
    state = { holds: new Map(), roots: new Map(), docSheets: new Map(), shadowSheets: new Map() };
    scope[STATE_KEY] = state;
  }

  const sheetHasRules = (sheet: CSSStyleSheet | null | undefined): boolean => {
    if (!sheet) return false;
    try { return Boolean(sheet.cssRules && sheet.cssRules.length > 0); } catch { return false; }
  };

  const isActive = (root: Document | ShadowRoot, rec: RootRecord): boolean => {
    try {
      if (rec.mode === "adopted") return sheetHasRules(rec.sheet) && Array.from(root.adoptedStyleSheets ?? []).includes(rec.sheet as CSSStyleSheet);
      return Boolean(rec.styleEl && rec.styleEl.isConnected !== false && sheetHasRules(rec.styleEl.sheet));
    } catch { return false; }
  };

  const removeRecord = (root: Document | ShadowRoot, rec: RootRecord): void => {
    if (rec.mode === "adopted" && rec.sheet) {
      try {
        const cur = Array.from(root.adoptedStyleSheets ?? []);
        if (cur.includes(rec.sheet)) root.adoptedStyleSheets = cur.filter((s) => s !== rec.sheet);
      } catch { /* detached */ }
    }
    if (rec.styleEl?.parentNode) {
      try { rec.styleEl.parentNode.removeChild(rec.styleEl); } catch { /* detached */ }
    }
  };

  const unroll = (): void => {
    for (const [root, rec] of state.roots.entries()) removeRecord(root, rec);
    state.roots.clear();
    state.docSheets.clear();
    state.shadowSheets.clear();
  };

  const releaseHold = (id: string): void => {
    const timer = state.holds.get(id);
    if (timer !== undefined) {
      if (timer !== null && typeof clearTimeout === "function") clearTimeout(timer);
      state.holds.delete(id);
    }
    if (state.holds.size === 0) unroll();
  };

  const clampedLease = Number.isFinite(leaseMs) ? Math.max(100, Math.min(30_000, Math.round(leaseMs))) : 10_000;
  const existingTimer = state.holds.get(holdId);
  if (existingTimer && typeof clearTimeout === "function") clearTimeout(existingTimer);
  const timer = typeof setTimeout === "function" ? setTimeout(() => releaseHold(holdId), clampedLease) : null;
  state.holds.set(holdId, timer);

  const tryAdopted = (root: Document | ShadowRoot, doc: Document, isShadow: boolean, css: string): RootRecord | null => {
    if (!("adoptedStyleSheets" in root)) return null;
    const cache = isShadow ? state.shadowSheets : state.docSheets;
    let sheet = cache.get(doc);
    if (!sheet || !sheetHasRules(sheet)) {
      const win = (doc.defaultView ?? (typeof window !== "undefined" ? window : globalThis)) as unknown as {
        readonly CSSStyleSheet?: new () => CSSStyleSheet;
      };
      const Ctor = win?.CSSStyleSheet;
      if (typeof Ctor !== "function") return null;
      try {
        const created = new Ctor();
        created.replaceSync(css);
        if (!sheetHasRules(created)) return null;
        cache.set(doc, created);
        sheet = created;
      } catch { return null; }
    }
    const activeSheet = sheet;
    try {
      const cur = Array.from(root.adoptedStyleSheets ?? []);
      if (!cur.includes(activeSheet)) root.adoptedStyleSheets = cur.concat([activeSheet]);
      return Array.from(root.adoptedStyleSheets ?? []).includes(activeSheet)
        ? { mode: "adopted", sheet: activeSheet, styleEl: null }
        : null;
    } catch { return null; }
  };

  const tryStyle = (root: Document | ShadowRoot, doc: Document, css: string): RootRecord | null => {
    let styleEl: HTMLStyleElement | null = null;
    try {
      const container = root.nodeType === 9 ? (doc.head ?? doc.documentElement) : root;
      if (!container || typeof doc.createElement !== "function") return null;
      styleEl = doc.createElement("style");
      styleEl.setAttribute(DATA_ATTR, "1");
      styleEl.textContent = css;
      container.appendChild(styleEl);
      if (sheetHasRules(styleEl.sheet)) return { mode: "style", sheet: null, styleEl };
    } catch { /* CSP or detached */ }
    if (styleEl?.parentNode) {
      try { styleEl.parentNode.removeChild(styleEl); } catch { /* ignore */ }
    }
    return null;
  };

  const applyToRoot = (root: Document | ShadowRoot): boolean => {
    const existing = state.roots.get(root);
    if (existing && isActive(root, existing)) return true;
    if (existing) {
      removeRecord(root, existing);
      state.roots.delete(root);
    }
    const isShadow = root.nodeType !== 9;
    const doc = isShadow ? (root as ShadowRoot).ownerDocument ?? document : (root as Document);
    const css = isShadow ? SHADOW_CSS : DOC_CSS;
    const rec = tryAdopted(root, doc, isShadow, css) ?? tryStyle(root, doc, css);
    if (!rec) return false;
    state.roots.set(root, rec);
    return true;
  };

  const verify = (roots: ReadonlySet<Document | ShadowRoot>): boolean => {
    if (!state.holds.has(holdId)) return false;
    for (const root of roots) {
      const rec = state.roots.get(root);
      if (!rec || !isActive(root, rec)) return false;
      const isShadow = root.nodeType !== 9;
      const doc = isShadow ? (root as ShadowRoot).ownerDocument ?? document : (root as Document);
      const win = doc.defaultView ?? (typeof window !== "undefined" ? window : (globalThis as unknown as Window));
      if (!win || typeof win.getComputedStyle !== "function") return false;
      let matched: NodeListOf<Element> | Element[];
      try { matched = root.querySelectorAll(SELF_QUERY); } catch { return false; }
      for (const el of matched) {
        try {
          const filter = String(win.getComputedStyle(el)?.filter ?? "");
          if (!BRIGHTNESS_ZERO_RE.test(filter)) return false;
        } catch { return false; }
      }
      if (isShadow) {
        const host = (root as ShadowRoot).host;
        if (host && typeof host.matches === "function") {
          let hostMatches = false;
          try { hostMatches = host.matches(SELF_QUERY); } catch { hostMatches = false; }
          if (hostMatches) {
            try {
              const filter = String(win.getComputedStyle(host)?.filter ?? "");
              if (!BRIGHTNESS_ZERO_RE.test(filter)) return false;
            } catch { return false; }
          }
        }
      }
    }
    return true;
  };

  return { applyToRoot, verify, release: () => releaseHold(holdId) };
}
