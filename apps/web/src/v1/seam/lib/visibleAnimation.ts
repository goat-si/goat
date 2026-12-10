// Seam replacement for v1 apps/web/src/lib/visibleAnimation.ts (scripts/v1-lift.d/motion.txt):
// pauses off-screen, hidden-tab, OS reduced-motion, in-app data-reduced-motion, and 20s idle
// data-motion-rest animations so idle tabs and cards hold zero GPU layers.
interface ObservedAnimation {
  readonly element: HTMLElement | SVGElement;
  intersecting: boolean;
}

const animations = new Map<Element, ObservedAnimation>();
let observer: IntersectionObserver | null = null;
let reducedMotion: MediaQueryList | null = null;
let rootAttrObserver: MutationObserver | null = null;

function isMotionSuppressed(): boolean {
  if (typeof document === "undefined") return true;
  if (document.visibilityState !== "visible") return true;
  if (reducedMotion?.matches) return true;
  const root = document.documentElement;
  if (!root) return false;
  return (
    root.getAttribute("data-reduced-motion") === "true" ||
    root.getAttribute("data-motion-rest") === "true"
  );
}

function updateAnimation(animation: ObservedAnimation): void {
  const running = animation.intersecting && !isMotionSuppressed();
  animation.element.style.setProperty("--visible-animation-state", running ? "running" : "paused");
  animation.element.style.setProperty(
    "--visible-animation-will-change",
    running ? "transform" : "auto",
  );
}

function updateAnimations(): void {
  for (const animation of animations.values()) updateAnimation(animation);
}

export function observeVisibleAnimation(element: HTMLElement | SVGElement | null) {
  if (element === null) return;
  element.style.setProperty("--visible-animation-state", "paused");
  element.style.setProperty("--visible-animation-will-change", "auto");
  if (typeof IntersectionObserver === "undefined") return;

  if (observer === null) {
    reducedMotion =
      typeof window !== "undefined" && typeof window.matchMedia === "function"
        ? window.matchMedia("(prefers-reduced-motion: reduce)")
        : null;
    reducedMotion?.addEventListener("change", updateAnimations);
    document.addEventListener("visibilitychange", updateAnimations);
    if (document.documentElement && typeof MutationObserver !== "undefined") {
      rootAttrObserver = new MutationObserver(updateAnimations);
      rootAttrObserver.observe(document.documentElement, {
        attributes: true,
        attributeFilter: ["data-reduced-motion", "data-motion-rest"],
      });
    }
    observer = new IntersectionObserver((entries, source) => {
      if (source !== observer) return;
      for (const entry of entries) {
        const animation = animations.get(entry.target);
        if (!animation) continue;
        animation.intersecting = entry.isIntersecting;
        updateAnimation(animation);
      }
    });
  }

  const animation: ObservedAnimation = { element, intersecting: false };
  animations.set(element, animation);
  observer.observe(element);

  return () => {
    if (animations.get(element) !== animation) return;
    animations.delete(element);
    observer?.unobserve(element);
    element.style.setProperty("--visible-animation-state", "paused");
    element.style.setProperty("--visible-animation-will-change", "auto");
    if (animations.size === 0) {
      observer?.disconnect();
      observer = null;
      reducedMotion?.removeEventListener("change", updateAnimations);
      reducedMotion = null;
      rootAttrObserver?.disconnect();
      rootAttrObserver = null;
      document.removeEventListener("visibilitychange", updateAnimations);
    }
  };
}
