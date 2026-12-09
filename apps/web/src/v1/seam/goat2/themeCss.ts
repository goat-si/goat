// Theme CSS on screen, lifted from GOAT 1 apps/web/src/themeCss.ts (applyThemeCss, same logic) and themeCssRejection.tsx
// (the refusal state) @916b5ccc1b2. The CSS comes with a host theme record: an agent's appearance.theme_set environment
// theme or a custom theme the host stores. GOAT 1's strict client sanitizer keeps only colors on the data-slot
// selectors it lists, scoped under [data-goat-theme-root] (set on <html> so portaled popups match too); anything else
// refuses the whole stylesheet, the palette colors still apply and ThemeCssRejectionNotice says why.
import { THEME_CSS_MAX_LENGTH } from "@goat/contracts";
import { isThemeCssResourceError } from "../../../../../../packages/v1/shared/src/themeCssErrors.ts";

export type ThemeCssRejection = false | "resource" | "invalid";

const THEME_ROOT_ATTRIBUTE = "data-goat-theme-root";

let revision = 0;
let sheet: CSSStyleSheet | null = null;
/** The CSS the last sync asked for; undefined is "none", NOT_SYNCED is "never asked". */
const NOT_SYNCED = Symbol("not-synced");
let requested: string | undefined | typeof NOT_SYNCED = NOT_SYNCED;
let rejected: ThemeCssRejection = false;
const listeners = new Set<() => void>();

function setRejected(next: ThemeCssRejection): void {
  if (rejected === next) return;
  rejected = next;
  for (const listener of listeners) listener();
}

export function getThemeCssRejection(): ThemeCssRejection {
  return rejected;
}

export function subscribeThemeCssRejection(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** GOAT 1 applyThemeCss: clears the previous stylesheet, then installs the sanitized one; throws on refused CSS. */
export async function applyThemeCss(css: string | undefined): Promise<void> {
  const current = ++revision;
  if (typeof document === "undefined" || typeof CSSStyleSheet === "undefined") return;
  if (sheet !== null) sheet.replaceSync("");
  if (!css) return;
  if (css.length > THEME_CSS_MAX_LENGTH) throw new Error("Theme CSS is too large");
  // css-tree is large: it loads only when a theme carries CSS, as GOAT 1 does.
  const { sanitizeThemeCss } = await import("../../../../../../packages/v1/shared/src/themeCssSanitizer.ts");
  const scoped = sanitizeThemeCss(css);
  if (current !== revision) return;
  document.documentElement.setAttribute(THEME_ROOT_ATTRIBUTE, "");
  if (sheet === null) {
    sheet = new CSSStyleSheet();
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  }
  sheet.replaceSync(scoped);
}

/**
 * Shows the active palette's CSS (or none). Repeated calls with the same CSS keep the stylesheet in place, so palette
 * re-applies never flash it off; a refusal is recorded for the notice and cleared by the next accepted sync.
 */
export function syncThemeCss(css: string | undefined): void {
  if (css === requested) return;
  requested = css;
  const current = revision + 1;
  applyThemeCss(css).then(
    () => {
      if (current === revision) setRejected(false);
    },
    (error: unknown) => {
      if (current !== revision) return;
      setRejected(isThemeCssResourceError(error) ? "resource" : "invalid");
    },
  );
}

export function __resetThemeCssForTests(): void {
  revision++;
  requested = NOT_SYNCED;
  sheet?.replaceSync("");
  setRejected(false);
}
