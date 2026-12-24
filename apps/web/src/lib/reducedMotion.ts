/**
 * The person asks for less motion, in the operating system (prefers-reduced-motion: reduce) or with the app's own Reduce
 * motion switch (html[data-reduced-motion="true"]). Read once at call time. Use it for motion that CSS cannot stop:
 * smooth scrolling from script and Web Animations.
 */
export function prefersReducedMotion(): boolean {
  return appRoot()?.getAttribute("data-reduced-motion") === "true" || systemQuery()?.matches === true;
}

/** Calls back when either of the two changes. */
export function subscribePrefersReducedMotion(changed: () => void): () => void {
  const system = systemQuery();
  system?.addEventListener?.("change", changed);
  const root = appRoot();
  const app = root && typeof MutationObserver !== "undefined" ? new MutationObserver(changed) : null;
  if (root) app?.observe(root, { attributes: true, attributeFilter: ["data-reduced-motion"] });
  return () => {
    system?.removeEventListener?.("change", changed);
    app?.disconnect();
  };
}

/** Undefined where the page has no root element. The app's switch is off there, and the system still has its say. */
function appRoot(): HTMLElement | undefined {
  return typeof document === "undefined" ? undefined : (document.documentElement ?? undefined);
}

function systemQuery(): MediaQueryList | undefined {
  const scope = typeof window === "undefined" ? globalThis : window;
  return typeof scope.matchMedia === "function" ? scope.matchMedia("(prefers-reduced-motion: reduce)") : undefined;
}
