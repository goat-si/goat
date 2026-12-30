// Layers 1 and 4 of appearance recovery on Web and Desktop: the review bar for an agent theme change (Keep,
// Save preset, Undo, with the host's deadline counting down) and the safe mode bar. It renders in a closed shadow
// root on its own element under <html>, outside <body> and the app tree, just below the top bar so it never covers
// the composer's Send or Stop, with `all: initial` and a stylesheet
// that reads no custom property: theme CSS selectors cannot cross the shadow boundary, inherited theme variables are
// never read, and the host sanitizer refuses every property that could hide, move, clip or filter the element. The
// colors here are fixed literals on purpose: a themeable token would let the theme it guards against restyle it.
import { useEffect, useState, useSyncExternalStore } from "react";
import { createRoot, type Root } from "react-dom/client";

import { getAppearancePaletteState, sendAppearanceThemeAction, subscribeAppearancePalette } from "../appearanceHostSync.ts";
import { exitSafeAppearance, safeAppearanceReason } from "../appearanceSafeMode.ts";
import { resetAppearanceToDefault } from "./appearanceRecovery.ts";
import { visibleInterval } from "../lib/visibleInterval.ts";
import { resolveHostOs, syncDocumentPlatformAttribute, type HostOs } from "../lib/platform.ts";
import { useWebT } from "../i18n/index.ts";

export const APPEARANCE_GUARD_TAG = "goat2-appearance-guard";

// Static per-OS font literals keep the closed shadow root isolated from page CSS custom properties.
const GUARD_OS_FONT_STACK: Readonly<Record<HostOs, string>> = {
  darwin: '-apple-system, BlinkMacSystemFont, "SF Pro Text", "Apple SD Gothic Neo", system-ui, sans-serif',
  win32: '"Segoe UI Variable Text", "Segoe UI", "Malgun Gothic", system-ui, sans-serif',
  linux: '"Inter", "Noto Sans KR", "Noto Sans CJK KR", system-ui, sans-serif',
};

export function buildGuardCss(os: HostOs): string {
  const font = GUARD_OS_FONT_STACK[os];
  const smoothing = os === "darwin" ? "-webkit-font-smoothing: antialiased;" : "-webkit-font-smoothing: auto;";
  return `
:host { all: initial; display: block; position: fixed; inset-inline: 0; top: 52px; z-index: 2147483647;
  pointer-events: none; contain: layout style; }
.bar { pointer-events: auto; box-sizing: border-box; margin: 0 auto; width: min(560px, calc(100vw - 32px));
  display: flex; align-items: center; gap: 12px; padding: 10px 12px; border-radius: 12px;
  background: #16161a; color: #f4f4f5; border: 1px solid #3f3f46;
  box-shadow: 0 8px 28px rgba(0, 0, 0, 0.45);
  font: 500 13px/1.35 ${font}; letter-spacing: 0; text-align: start; ${smoothing} }
.text { flex: 1 1 auto; min-width: 0; display: flex; flex-direction: column; gap: 2px; }
.title { font-weight: 600; color: #ffffff; }
.detail { color: #c7c7cc; font-weight: 400; }
.actions { display: flex; gap: 6px; flex: 0 0 auto; }
button { all: unset; box-sizing: border-box; cursor: pointer; padding: 6px 10px; border-radius: 8px;
  font: 600 12px/1.2 ${font}; color: #f4f4f5; background: #27272a;
  border: 1px solid #52525b; white-space: nowrap; }
button:hover { background: #3f3f46; }
button:focus-visible { outline: 2px solid #8ab4ff; outline-offset: 2px; }
button.primary { background: #f4f4f5; color: #111113; border-color: #f4f4f5; }
button.primary:hover { background: #ffffff; }
button[disabled] { cursor: default; opacity: 0.6; }
`;
}

function useNow(active: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  // ratchet-allow react-effect-hooks -- ticks the review countdown only while a review is open.
  useEffect(() => {
    if (!active) return;
    return visibleInterval(() => setNow(Date.now()), 250);
  }, [active]);
  return now;
}

function GuardBar() {
  const webT = useWebT();
  const appearance = useSyncExternalStore(subscribeAppearancePalette, getAppearancePaletteState, getAppearancePaletteState);
  const safeReason = safeAppearanceReason();
  const review = appearance.themeReview;
  const now = useNow(review !== null);
  const [busy, setBusy] = useState(false);

  if (safeReason) {
    return (
      <div className="bar" role="status" data-guard="safe-mode">
        <div className="text">
          <span className="title">{webT("themeGuard.safeTitle")}</span>
          <span className="detail">
            {safeReason === "crash-loop"
              ? webT("themeGuard.safeCrashLoop")
              : webT("themeGuard.safeRequested")}
          </span>
        </div>
        <div className="actions">
          <button type="button" data-guard-action="reset" disabled={busy} onClick={() => {
            setBusy(true);
            void resetAppearanceToDefault().finally(() => setBusy(false));
          }}>
            {webT("themeGuard.resetDefault")}
          </button>
          <button type="button" className="primary" data-guard-action="exit" onClick={() => exitSafeAppearance()}>
            {webT("themeGuard.exitSafe")}
          </button>
        </div>
      </div>
    );
  }
  if (!review) return null;
  const deadline = Date.parse(review.expiresAt);
  const seconds = Number.isFinite(deadline) ? Math.max(0, Math.min(15, Math.ceil((deadline - now) / 1000))) : 0;
  const theme = appearance.environmentTheme;
  // Saving the same theme again replaces its preset. The agent theme's own id and presets with another name stay theirs.
  const unusable = new Set([theme?.id, ...appearance.customThemes.flatMap(({ id, label }) => (label === theme?.label ? [] : [id]))]);
  const name = theme && review.applied.themeId === theme.id ? theme.label : webT("themeGuard.layoutChange");
  const act = (action: Parameters<typeof sendAppearanceThemeAction>[0]) => {
    setBusy(true);
    void sendAppearanceThemeAction(action).finally(() => setBusy(false));
  };
  return (
    <div className="bar" role="alertdialog" aria-live="polite" data-guard="review" data-generation={review.generation}>
      <div className="text">
        <span className="title">{webT("themeGuard.reviewTitle")}</span>
        <span className="detail" data-guard-countdown={seconds}>
          {webT("themeGuard.reviewDetail", { name, seconds })}
        </span>
      </div>
      <div className="actions">
        <button type="button" data-guard-action="undo" disabled={busy} onClick={() => act({ kind: "revert", generation: review.generation })}>
          {webT("themeGuard.undo")}
        </button>
        {theme ? (
          <button type="button" data-guard-action="save" disabled={busy} onClick={() => act({
            kind: "keep",
            generation: review.generation,
            saveAs: { id: presetId(theme.id, unusable), label: theme.label },
          })}>
            {webT("themeGuard.savePreset")}
          </button>
        ) : null}
        <button type="button" className="primary" data-guard-action="keep" disabled={busy} onClick={() => act({ kind: "keep", generation: review.generation })}>
          {webT("themeGuard.keep")}
        </button>
      </div>
    </div>
  );
}

/** A custom theme id for a saved copy of an agent theme: `custom-<id>` cut to the host's 128-byte id limit, numbered past unusable ids. */
export function presetId(themeId: string, unusable: ReadonlySet<string | undefined> = new Set()): string {
  const safe = themeId.replace(/[^A-Za-z0-9_-]/g, "-").replace(/^custom-/, "");
  for (let copy = 1; ; copy += 1) {
    const suffix = copy === 1 ? "" : "-" + copy;
    const id = ("custom-" + (safe || "theme")).slice(0, 128 - suffix.length) + suffix;
    if (!unusable.has(id)) return id;
  }
}

let mounted: { readonly element: HTMLElement; readonly root: Root; readonly shadow: ShadowRoot } | null = null;

/**
 * Mounts the guard once per document; the returned function removes it. `onMount` receives the closed shadow root
 * (nothing else can reach it; tests read the bar through it).
 */
export function mountAppearanceGuard(options: { readonly onMount?: (shadow: ShadowRoot) => void } = {}): () => void {
  if (typeof document === "undefined" || !document.documentElement) return () => {};
  syncDocumentPlatformAttribute(document);
  if (mounted) return () => {};
  const element = document.createElement(APPEARANCE_GUARD_TAG);
  const shadow = element.attachShadow({ mode: "closed" });
  const style = document.createElement("style");
  style.textContent = buildGuardCss(resolveHostOs());
  const container = document.createElement("div");
  shadow.append(style, container);
  document.documentElement.append(element);
  const root = createRoot(container);
  root.render(<GuardBar />);
  mounted = { element, root, shadow };
  options.onMount?.(shadow);
  return () => {
    if (!mounted || mounted.element !== element) return;
    const { root: guardRoot } = mounted;
    mounted.element.remove();
    mounted = null;
    // Unmounting a root inside another root's commit (this runs from an effect cleanup) must wait for it to finish.
    queueMicrotask(() => guardRoot.unmount());
  };
}

