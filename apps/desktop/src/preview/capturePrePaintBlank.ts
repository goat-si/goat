// Isolated-world pre-paint visual secret-field blanking, TOCTOU timeOrigin checks,
// paint settle aggregation, retry policy, and screencast blankSince admission gate.
import type { FrameRecord } from "./captureRedactionFrame.ts";
import type { FrameVerification } from "./captureRedactionTypes.ts";
import { isCapturePageTimeout, PreviewCaptureRedactionError, type PreviewCaptureRedactionSubreason } from "./ManagerErrors.ts";

export const PREPAINT_BLANK_LEASE_MS = 10_000;
export const PREPAINT_PAINT_SETTLE_TIMEOUT_MS = 1_000;
const MAX_NAVIGATION_RETRY_ATTEMPTS = 3;

const TOKENS = [
  "current-password",
  "new-password",
  "one-time-code",
  "cc-number",
  "cc-csc",
  "cc-exp",
  "cc-exp-month",
  "cc-exp-year",
] as const;

const PREPAINT_SELF_QUERY = [
  '[data-sensitive]:not([data-sensitive="false" i])',
  'input[type="password" i]',
  ...TOKENS.map((t) => `[autocomplete~="${t}" i]`),
].join(", ");

const SELF_DECL =
  "filter: brightness(0) !important; background: #000 !important; background-color: #000 !important; " +
  "background-image: none !important; color: transparent !important; -webkit-text-fill-color: transparent !important; " +
  "caret-color: transparent !important; text-shadow: none !important; -webkit-text-stroke-color: transparent !important; " +
  "-webkit-text-stroke-width: 0 !important; mix-blend-mode: normal !important; backdrop-filter: none !important; " +
  "transition: none !important; animation: none !important; forced-color-adjust: none !important;";
const INNER_DECL =
  "visibility: hidden !important; color: transparent !important; -webkit-text-fill-color: transparent !important; " +
  "text-shadow: none !important; transition: none !important; animation: none !important;";

function buildPrePaintCss(isShadow: boolean): string {
  const selectors = PREPAINT_SELF_QUERY.split(", ");
  const inner = selectors.flatMap((s) => [`${s} *`, `${s}::before`, `${s}::after`, `${s}::placeholder`, `${s}::selection`]);
  const rules = [`${PREPAINT_SELF_QUERY} { ${SELF_DECL} }`, `${inner.join(", ")} { ${INNER_DECL} }`];
  if (isShadow) {
    const hosts = [':host([data-sensitive]:not([data-sensitive="false" i]))', ...TOKENS.map((t) => `:host([autocomplete~="${t}" i])`)];
    const hostInner = hosts.flatMap((h) => [`${h} *`, `${h}::before`, `${h}::after`]);
    rules.push(`${hosts.join(", ")} { ${SELF_DECL} }`, `${hostInner.join(", ")} { ${INNER_DECL} }`);
  }
  return rules.join("\n");
}

export const PREPAINT_CSS_CONFIG = {
  query: PREPAINT_SELF_QUERY,
  docCss: buildPrePaintCss(false),
  shadowCss: buildPrePaintCss(true),
} as const;

export interface PrePaintBlankHandle {
  readonly applyToRoot: (root: Document | ShadowRoot) => boolean;
  readonly verify: (roots: ReadonlySet<Document | ShadowRoot>) => boolean;
  readonly release: () => void;
  readonly timeOrigin: () => number | undefined;
  readonly paintedTimestamp: () => number;
  readonly painted: (waitMs: number, hasPaused: boolean, nudge: (away: boolean) => void) => Promise<{ readonly ok: boolean; readonly paintedTimestamp: number }>;
}

export interface PrePaintSpec {
  readonly make: PrePaintBlankFactory;
  readonly leaseMs: number;
  readonly config: PrePaintBlankConfig;
  readonly apply: PrePaintRootApplier;
  readonly verify: PrePaintRootVerifier;
  readonly checkStyle: PrePaintStyleChecker;
}

export type PrePaintBlankConfig = typeof PREPAINT_CSS_CONFIG;
export type PrePaintStyleChecker = (cs: CSSStyleDeclaration | null | undefined) => boolean;
export type PrePaintRootApplier = (root: Document | ShadowRoot, state: PrePaintBlankState, config: PrePaintBlankConfig) => boolean;
export type PrePaintRootVerifier = (roots: ReadonlySet<Document | ShadowRoot>, state: PrePaintBlankState, holdId: string, query: string, checkStyle: PrePaintStyleChecker) => boolean;
export type PrePaintBlankFactory = (
  holdId: string,
  leaseMs?: number,
  config?: PrePaintBlankConfig,
  applyRoot?: PrePaintRootApplier,
  verifyRoots?: PrePaintRootVerifier,
  checkStyle?: PrePaintStyleChecker,
) => PrePaintBlankHandle;

export interface PrePaintRootRec {
  readonly mode: "adopted" | "style";
  readonly sheet: CSSStyleSheet | null;
  readonly styleEl: HTMLStyleElement | null;
}

export interface PrePaintBlankState {
  readonly holds: Map<string, ReturnType<typeof setTimeout> | null>;
  readonly roots: Map<Document | ShadowRoot, PrePaintRootRec>;
  readonly sheets: Map<string, WeakMap<Document, CSSStyleSheet>>;
}

/** Admission filter for screencast frames: drops frames whose metadata.timestamp (Unix seconds) precedes blankSince. */
export function shouldAdmitScreencastFrame(
  metadataTimestampSecs: number | undefined,
  blankSinceSecs: number | undefined,
): boolean {
  if (blankSinceSecs === undefined || !Number.isFinite(blankSinceSecs) || blankSinceSecs <= 0) return true;
  if (metadataTimestampSecs === undefined || !Number.isFinite(metadataTimestampSecs) || metadataTimestampSecs <= 0) return false;
  return metadataTimestampSecs >= blankSinceSecs;
}

export function verifyPrePaintElementStyle(cs: CSSStyleDeclaration | null | undefined): boolean {
  if (!cs || !/\bbrightness\(\s*0(?:\.0+)?%?\s*\)/i.test(String(cs.filter ?? ""))) return false;
  const parseAlpha = (raw: string | undefined): number | null => {
    if (typeof raw !== "string") return null;
    const s = raw.trim().toLowerCase();
    if (s === "transparent") return 0;
    const m = /^rgba?\(\s*[^,/\s]+(?:\s*,\s*|\s+)[^,/\s]+(?:\s*,\s*|\s+)[^,/\s]+(?:\s*(?:,|\/)\s*([\d.]+%?))?\s*\)$/.exec(s);
    if (!m) return null;
    if (m[1] === undefined) return 1;
    const n = m[1].endsWith("%") ? parseFloat(m[1]) / 100 : parseFloat(m[1]);
    return Number.isFinite(n) ? n : null;
  };
  const bgAlpha = parseAlpha(cs.backgroundColor);
  if (bgAlpha !== null && bgAlpha >= 0.99) return true;
  const colorAlpha = parseAlpha(cs.color);
  if (colorAlpha !== 0) return false;
  const fillRaw = typeof cs.getPropertyValue === "function" ? cs.getPropertyValue("-webkit-text-fill-color") : "";
  const fillAlpha = fillRaw ? parseAlpha(fillRaw) : colorAlpha;
  return fillAlpha === null || fillAlpha === 0;
}

export function applyPrePaintRoot(
  root: Document | ShadowRoot,
  state: PrePaintBlankState,
  config: PrePaintBlankConfig,
): boolean {
  const hasRules = (s: CSSStyleSheet | null | undefined): boolean => {
    try { return Boolean(s && s.disabled !== true && s.cssRules.length > 0); } catch { return false; }
  };
  const existing = state.roots.get(root);
  if (existing) {
    try {
      const ok = existing.mode === "adopted"
        ? hasRules(existing.sheet) && Array.from(root.adoptedStyleSheets ?? []).includes(existing.sheet as CSSStyleSheet)
        : Boolean(existing.styleEl && existing.styleEl.isConnected !== false && hasRules(existing.styleEl.sheet));
      if (ok) return true;
    } catch { /* re-inject */ }
  }
  const isShadow = root.nodeType !== 9;
  const doc = isShadow ? ((root as ShadowRoot).ownerDocument ?? document) : (root as Document);
  const css = isShadow ? config.shadowCss : config.docCss;
  const win = (doc.defaultView ?? globalThis) as unknown as { readonly CSSStyleSheet?: new () => CSSStyleSheet };
  let rec: PrePaintRootRec | null = null;
  if ("adoptedStyleSheets" in root && typeof win.CSSStyleSheet === "function") {
    try {
      const bucket = state.sheets.get(isShadow ? "shadow" : "doc");
      let sheet = bucket?.get(doc);
      if (!sheet || !hasRules(sheet)) { sheet = new win.CSSStyleSheet(); sheet.replaceSync(css); bucket?.set(doc, sheet); }
      const cur = Array.from(root.adoptedStyleSheets ?? []);
      if (!cur.includes(sheet)) root.adoptedStyleSheets = cur.concat([sheet]);
      if (Array.from(root.adoptedStyleSheets ?? []).includes(sheet)) rec = { mode: "adopted", sheet, styleEl: null };
    } catch { /* fallback to style */ }
  }
  if (!rec) {
    try {
      const styleEl = doc.createElement("style");
      styleEl.textContent = css;
      (isShadow ? root : (doc.head ?? doc.documentElement)).appendChild(styleEl);
      if (hasRules(styleEl.sheet)) rec = { mode: "style", sheet: null, styleEl };
      else styleEl.parentNode?.removeChild(styleEl);
    } catch { /* CSP blocked */ }
  }
  if (!rec) return false;
  state.roots.set(root, rec);
  return true;
}

export function verifyPrePaintRoots(
  roots: ReadonlySet<Document | ShadowRoot>,
  state: PrePaintBlankState,
  holdId: string,
  query: string,
  checkStyle: PrePaintStyleChecker = verifyPrePaintElementStyle,
): boolean {
  if (!state.holds.has(holdId)) return false;
  const active = (root: Document | ShadowRoot, rec: PrePaintRootRec): boolean => {
    try {
      if (rec.mode === "adopted") return Boolean(rec.sheet && rec.sheet.disabled !== true && rec.sheet.cssRules.length > 0 && Array.from(root.adoptedStyleSheets ?? []).includes(rec.sheet));
      return Boolean(rec.styleEl && rec.styleEl.isConnected !== false && rec.styleEl.sheet && rec.styleEl.sheet.disabled !== true && rec.styleEl.sheet.cssRules.length > 0);
    } catch { return false; }
  };
  for (const root of roots) {
    const rec = state.roots.get(root);
    if (!rec || !active(root, rec)) return false;
    const isShadow = root.nodeType !== 9;
    const doc = isShadow ? ((root as ShadowRoot).ownerDocument ?? document) : (root as Document);
    const win = doc.defaultView ?? (globalThis as unknown as Window);
    const targets: Element[] = Array.from(root.querySelectorAll(query));
    if (isShadow && (root as ShadowRoot).host?.matches?.(query)) targets.push((root as ShadowRoot).host);
    for (const el of targets) {
      if (!checkStyle(win.getComputedStyle(el))) return false;
    }
  }
  return true;
}

/** Isolated-world pre-paint blanker serialized into captureRedactionPage. */
export function capturePrePaintBlank(
  holdId: string,
  leaseMs = 10_000,
  config: PrePaintBlankConfig = { query: "", docCss: "", shadowCss: "" },
  applyRoot: PrePaintRootApplier = applyPrePaintRoot,
  verifyRoots: PrePaintRootVerifier = verifyPrePaintRoots,
  checkStyle: PrePaintStyleChecker = verifyPrePaintElementStyle,
): PrePaintBlankHandle {
  const scope = globalThis as unknown as Record<string, unknown>;
  const state = (scope["__goat2_desktop_prepaint_blank__"] ??= {
    holds: new Map(), roots: new Map(), sheets: new Map([["doc", new WeakMap()], ["shadow", new WeakMap()]]),
  }) as PrePaintBlankState;
  const release = (): void => {
    const t = state.holds.get(holdId);
    if (t && typeof clearTimeout === "function") clearTimeout(t);
    state.holds.delete(holdId);
    if (state.holds.size !== 0) return;
    for (const [r, rec] of state.roots.entries()) {
      try {
        if (rec.mode === "adopted" && rec.sheet) r.adoptedStyleSheets = Array.from(r.adoptedStyleSheets ?? []).filter((s) => s !== rec.sheet);
        rec.styleEl?.parentNode?.removeChild(rec.styleEl);
      } catch { /* detached */ }
    }
    state.roots.clear();
  };
  const clamped = Number.isFinite(leaseMs) ? Math.max(100, Math.min(30_000, Math.round(leaseMs))) : 10_000;
  const prev = state.holds.get(holdId);
  if (prev && typeof clearTimeout === "function") clearTimeout(prev);
  state.holds.set(holdId, typeof setTimeout === "function" ? setTimeout(release, clamped) : null);
  const paintedTimestamp = (): number =>
    Math.max(typeof performance !== "undefined" && Number.isFinite(performance.timeOrigin) ? performance.timeOrigin + performance.now() : 0, Date.now());
  const painted = (waitMs: number, hasPaused: boolean, nudge: (away: boolean) => void): Promise<{ readonly ok: boolean; readonly paintedTimestamp: number }> =>
    new Promise((done) => {
      let over = false;
      const finish = (ok: boolean): void => { if (!over) { over = true; nudge(false); done({ ok, paintedTimestamp: paintedTimestamp() }); } };
      const timer = setTimeout(() => finish(document.visibilityState === "hidden"), waitMs);
      const afterPaint = (then: () => void): void => { if (typeof requestAnimationFrame === "function") requestAnimationFrame(() => requestAnimationFrame(() => { if (!over) then(); })); };
      const settled = (): void => { if (typeof clearTimeout === "function") clearTimeout(timer); finish(true); };
      if (!hasPaused) { afterPaint(settled); return; }
      nudge(true);
      afterPaint(() => { nudge(false); afterPaint(settled); });
    });
  return {
    applyToRoot: (root) => applyRoot(root, state, config),
    verify: (roots) => verifyRoots(roots, state, holdId, config.query, checkStyle),
    release,
    timeOrigin: () => (typeof performance !== "undefined" && Number.isFinite(performance.timeOrigin) ? performance.timeOrigin : undefined),
    paintedTimestamp,
    painted,
  };
}

export function checkFrameTimeOrigin(
  frame: FrameRecord,
  result: FrameVerification | undefined,
  failFrame: (frame: FrameRecord, step: string, cause: unknown) => void,
  refuse: (reason: PreviewCaptureRedactionError["reason"], cause?: unknown, meta?: { readonly subreason?: PreviewCaptureRedactionSubreason; readonly navigatedFrameIds?: ReadonlyArray<string>; readonly frame?: FrameRecord }) => PreviewCaptureRedactionError,
): boolean {
  if (typeof result?.timeOrigin !== "number" || !Number.isFinite(result.timeOrigin)) return true;
  if (frame.timeOrigin === undefined) { frame.timeOrigin = result.timeOrigin; return true; }
  if (result.timeOrigin === frame.timeOrigin) return true;
  const err = new Error(`frame ${frame.frameId} performance.timeOrigin changed during capture`);
  if (!frame.isTop && !frame.ownerShown) { failFrame(frame, "verify", err); return false; }
  throw refuse("verification-mismatch", err, { subreason: frame.isTop ? "top-frame-navigated" : "subframe-navigated", navigatedFrameIds: [frame.frameId], frame });
}

export async function settleVerifiedFrames(
  frames: Iterable<FrameRecord>,
  callHelper: <A>(frame: FrameRecord, method: string, ...args: ReadonlyArray<unknown>) => Promise<A>,
  log: (line: string) => void,
): Promise<number | undefined> {
  let maxPaintedMs = 0;
  await Promise.all([...frames].filter((f) => f.state === "verified").map(async (frame) => {
    try {
      const res = await callHelper<boolean | { readonly ok?: boolean; readonly paintedTimestamp?: number }>(
        frame, "painted", frame.isTop ? PREPAINT_PAINT_SETTLE_TIMEOUT_MS : 250,
      );
      if (res === false || (typeof res === "object" && res !== null && res.ok === false)) {
        throw new Error(`paint settle timed out in frame ${frame.frameId}`);
      }
      const ts = typeof res === "object" && res !== null && typeof res.paintedTimestamp === "number" && Number.isFinite(res.paintedTimestamp)
        ? res.paintedTimestamp : Date.now();
      frame.paintedTimestamp = ts;
      if (ts > maxPaintedMs) maxPaintedMs = ts;
    } catch (cause: unknown) {
      if (frame.isTop) throw cause;
      log(`capture redaction: no paint seen in frame ${frame.frameId}: ${String(cause)}`);
    }
  }));
  return maxPaintedMs > 0 ? maxPaintedMs / 1_000 : undefined;
}

export async function runWithCaptureRetries<A>(args: {
  readonly attempt: (keepHiddenFrameIds: ReadonlyArray<string>, singleCapture: boolean) => Promise<A>;
  readonly allowTimeoutRetry: boolean;
  readonly allowNavigationRetry: boolean;
  readonly onRetry: (meta: { readonly timedOut: boolean; readonly navigated: ReadonlyArray<string>; readonly attempt: number }) => Promise<void>;
}): Promise<A> {
  const keepHidden = new Set<string>();
  let timeoutRetries = 0;
  let navRetries = 0;
  for (;;) {
    try {
      return await args.attempt([...keepHidden], timeoutRetries > 0);
    } catch (error) {
      const timedOut = args.allowTimeoutRetry && timeoutRetries === 0 && isCapturePageTimeout(error);
      const isNav = args.allowNavigationRetry && error instanceof PreviewCaptureRedactionError &&
        (error.subreason === "subframe-navigated" || error.subreason === "top-frame-navigated") &&
        navRetries + 1 < MAX_NAVIGATION_RETRY_ATTEMPTS;
      if (!timedOut && !isNav) throw error;
      const navigated = error instanceof PreviewCaptureRedactionError && error.subreason === "subframe-navigated"
        ? (error.navigatedFrameIds ?? []) : [];
      for (const id of navigated) keepHidden.add(id);
      if (timedOut) timeoutRetries += 1;
      else navRetries += 1;
      await args.onRetry({ timedOut, navigated, attempt: navRetries });
    }
  }
}
