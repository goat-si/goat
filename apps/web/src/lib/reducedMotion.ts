/**
 * The person asks for less motion, in the operating system (prefers-reduced-motion: reduce) or with the app's own Reduce
 * motion switch (html[data-reduced-motion="true"]). Read once at call time. Use it for motion that CSS cannot stop:
 * smooth scrolling from script and Web Animations.
 */
export function prefersReducedMotion(): boolean {
  if (typeof document !== "undefined" && document.documentElement.getAttribute("data-reduced-motion") === "true") return true;
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

/** Calls back when either of the two changes. */
export function subscribePrefersReducedMotion(changed: () => void): () => void {
  if (typeof window === "undefined" || typeof document === "undefined") return () => {};
  const system = typeof window.matchMedia === "function" ? window.matchMedia("(prefers-reduced-motion: reduce)") : null;
  system?.addEventListener?.("change", changed);
  const app = typeof MutationObserver === "undefined" ? null : new MutationObserver(changed);
  app?.observe(document.documentElement, { attributes: true, attributeFilter: ["data-reduced-motion"] });
  return () => {
    system?.removeEventListener?.("change", changed);
    app?.disconnect();
  };
}
