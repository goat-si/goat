import type { FrameVerification, MaskGeometry } from "./captureRedactionTypes.ts";

// Serialized into each frame's isolated world. Never put page text in the binding.
export function recordingOverlay(roots: ReadonlySet<Document | ShadowRoot>, signalPrivate: () => void) {
  const host = document.createElement("div");
  const canPromote = typeof host.showPopover === "function";
  if (canPromote) host.setAttribute("popover", "manual");
  const shadow = host.attachShadow({ mode: "closed" });
  const style = document.createElement("style");
  style.textContent =
    ":host { all: initial !important; position: fixed !important; inset: 0 !important; " +
    "margin: 0 !important; padding: 0 !important; border: 0 !important; background: transparent !important; " +
    "width: 100vw !important; height: 100vh !important; pointer-events: none !important; " +
    "z-index: 2147483647 !important; overflow: hidden !important; contain: layout style paint !important; " +
    "display: block !important; visibility: visible !important; opacity: 1 !important; }\n" +
    ".b { position: fixed !important; background: #808080 !important; pointer-events: none !important; " +
    "box-sizing: border-box !important; margin: 0 !important; padding: 0 !important; border: 0 !important; }";
  const layer = document.createElement("div");
  shadow.appendChild(style);
  shadow.appendChild(layer);
  const boxes: HTMLDivElement[] = [];
  let topLayer = new Set<Element>();
  let fault: "pending" | "reported" | null = null;
  let blackout: CSSStyleSheet | undefined;
  const coveredRoots = new Set<Document | ShadowRoot>();

  function cover() {
    const notify = fault === null;
    fault ??= "pending";
    try {
      // A failed popover cannot hide a dialog above it. Suppress the document
      // and each top layer independently until a full check can place masks.
      layer.style.cssText = "position:fixed;inset:0;background:#808080";
      if (typeof CSSStyleSheet !== "undefined") {
        if (!blackout) {
          blackout = new CSSStyleSheet();
          blackout.replaceSync(":root, :modal, :popover-open, :fullscreen { opacity: 0 !important; transition: none !important; animation: none !important }");
        }
        for (const root of roots) {
          if (!root.adoptedStyleSheets.includes(blackout)) root.adoptedStyleSheets.push(blackout);
          coveredRoots.add(root);
        }
      }
    } finally {
      if (notify) signalPrivate();
    }
  }

  function uncover() {
    if (blackout) {
      for (const root of coveredRoots) {
        const sheets = root.adoptedStyleSheets, index = sheets.indexOf(blackout);
        if (index >= 0) sheets.splice(index, 1);
      }
      coveredRoots.clear();
      blackout = undefined;
    }
    layer.style.cssText = "";
  }

  function promote(force: boolean) {
    const docEl = document.documentElement;
    if (host.parentNode !== docEl) docEl.appendChild(host);
    const others = [...roots].flatMap(root => [...root.querySelectorAll(":modal, :popover-open")]).filter(el => el !== host);
    if (canPromote) {
      const open = host.matches(":popover-open");
      if (force || !open || others.some(el => !topLayer.has(el))) {
        if (open) host.hidePopover();
        host.showPopover();
      }
      if (!host.matches(":popover-open")) return false;
    } else if (others.length) return false;
    topLayer = new Set(others);
    const cs = getComputedStyle(host);
    return host.isConnected && host.parentNode === docEl && cs.display !== "none" && cs.visibility !== "hidden" && cs.opacity !== "0";
  }

  function sync(measure: () => MaskGeometry, when: "change" | "verify" | "force" | "frame"): FrameVerification {
    const verify = when === "verify";
    const refused = { ok: false, failures: 1, forced: 0 };
    try {
      // A transient failure must reach at least one host check. Neither a
      // mutation nor the next animation frame can take back that refusal.
      if (fault) {
        if (!verify || fault === "pending") {
          if (verify) fault = "reported";
          cover();
          return refused;
        }
        uncover();
      }
      if (!promote(when === "force")) throw new Error("Mask layer unavailable");
      const geometry = measure();
      if (geometry.failures) throw new Error("Mask position unknown");
      const { rects } = geometry;
      while (boxes.length < rects.length) {
        const box = Object.assign(document.createElement("div"), { className: "b" });
        layer.appendChild(box);
        boxes.push(box);
      }
      for (const [i, box] of boxes.entries()) {
        const r = rects[i];
        if (r) Object.assign(box.style, { left: r.x + "px", top: r.y + "px", width: r.width + "px", height: r.height + "px" });
        box.style.display = r ? "block" : "none";
      }
      fault = null;
      return { ...geometry, ok: true, forced: 0 };
    } catch {
      cover();
      if (verify) fault = "reported";
      return refused;
    }
  }

  function cleanup() {
    uncover();
    host.parentNode?.removeChild(host);
  }
  return { host, shadow, sync, cleanup };
}
