// Theme CSS on screen, lifted from GOAT 1 apps/web/src/themeCss.ts (applyThemeCss, same logic) and themeCssRejection.tsx
// (the refusal state) @916b5ccc1b2. The CSS comes with a host theme record: an agent's appearance.theme_set environment
// theme or a custom theme the host stores. GOAT 1's strict client sanitizer keeps only colors on the data-slot
// selectors it lists, scoped under [data-goat-theme-root] (set on <html> so portaled popups match too); anything else
// refuses the whole stylesheet, the palette colors still apply and ThemeCssRejectionNotice says why.
import { THEME_CSS_MAX_LENGTH } from "@goat2/contracts";
import { isThemeCssResourceError } from "@goat2/client/theme-css-errors";

export type ThemeCssRejection = false | "resource" | "invalid";

const THEME_ROOT_ATTRIBUTE = "data-goat-theme-root";

let revision = 0;
let sheet: CSSStyleSheet | null = null;
/** The CSS the last sync asked for; undefined is "none", NOT_SYNCED is "never asked". */
const NOT_SYNCED = Symbol("not-synced");
let requested: string | undefined | typeof NOT_SYNCED = NOT_SYNCED;
let rejected: ThemeCssRejection = false;
// A person closed the notice for the refused stylesheet now requested (PR-038); a new stylesheet clears it.
let dismissed = false;
const listeners = new Set<() => void>();

function notify(): void {
  for (const listener of listeners) listener();
}

function setRejected(next: ThemeCssRejection): void {
  if (rejected === next) return;
  rejected = next;
  if (next === false) dismissed = false;
  notify();
}

/** The refusal the notice shows: none once a person closed it for the stylesheet now requested. */
export function getThemeCssRejectionNotice(): ThemeCssRejection {
  return dismissed ? false : rejected;
}

/** Closes the notice for the refused stylesheet now requested; a different stylesheet that is refused shows it again. */
export function dismissThemeCssRejection(): void {
  if (rejected === false || dismissed) return;
  dismissed = true;
  notify();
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
  const { exemptProtectedParts, sanitizeThemeCss } = await import("./lib/themeCssSanitizer.ts");
  const scoped = exemptProtectedParts(sanitizeThemeCss(css));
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
      const next = isThemeCssResourceError(error) ? "resource" : "invalid";
      // A newly refused stylesheet shows the notice again, even when a closed one was refused the same way.
      if (dismissed) {
        dismissed = false;
        rejected = next;
        notify();
      } else {
        setRejected(next);
      }
    },
  );
}

export function __resetThemeCssForTests(): void {
  revision++;
  requested = NOT_SYNCED;
  sheet?.replaceSync("");
  dismissed = false;
  setRejected(false);
}
