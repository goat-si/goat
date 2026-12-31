// The control bar GOAT shows on a tab it drives: its isolated-world scripts, and how agent input passes through it.
// Pure CSSOM and WAAPI, so strict CSP and Trusted Types pages stay intact.

import { isRecord } from "./protocol.ts";

export const OVERLAY_AUTO_FADE_MS = 120_000;
/** What GOAT keeps in its own world. An element of the page with that id answers to the name as well, but is no own property. */
const own = (name: string): string => `(Object.hasOwn(globalThis, "${name}") ? globalThis.${name} : undefined)`;
/** The bar GOAT put on the page, and the sheet that hides it or lets input through. */
export const OWN_BAR = own("__goat2OverlayHost");
const OWN_MODE = own("__goat2OverlayMode");
const REMOVE_BAR = `${OWN_BAR}?.remove();`;
export const ISOLATED_WORLD_NAME = "goat2-isolated";

/**
 * Pure CSSOM + WAAPI isolated-world expression that mounts a neutral monochrome control pill on
 * `document.documentElement` (`<html>`, never `<body>`) with zero `innerHTML` and zero `<style>`
 * text injection so strict CSP and Trusted Types pages remain intact.
 */
export function buildOverlayInstallScript(autoFadeMs: number = OVERLAY_AUTO_FADE_MS): string {
  const fadeMs = Math.max(1_000, Math.floor(autoFadeMs));
  return `(() => {
    const rootEl = document.documentElement;
    if (!rootEl) return { mounted: false };

    ${REMOVE_BAR}

    const host = document.createElement("div");
    host.style.position = "fixed";
    host.style.top = "12px";
    host.style.right = "12px";
    host.style.zIndex = "2147483647";
    host.style.pointerEvents = "auto";
    host.style.display = "block";
    host.style.opacity = "1";
    // Before Chrome 148 a new debugger session has a world of its own, which does not know the bar of the one before.
    for (const el of [...rootEl.children]) if (el.localName === "div" && !el.firstChild && el.style?.cssText === host.style.cssText) el.remove();
    const shadow = host.attachShadow({ mode: "closed" });
    // Changes to this sheet are no page mutations, so a screenshot's before and after checks still agree.
    const mode = new CSSStyleSheet();
    globalThis.__goat2OverlayMode = mode;

    const bar = document.createElement("div");
    bar.setAttribute("role", "status");
    bar.setAttribute("aria-live", "polite");
    bar.style.display = "flex";
    bar.style.alignItems = "center";
    bar.style.gap = "8px";
    bar.style.padding = "6px 10px";
    bar.style.borderRadius = "10px";
    bar.style.border = "1px solid rgba(255, 255, 255, 0.14)";
    bar.style.backgroundColor = "#0F0F10";
    bar.style.color = "#F3F3F4";
    bar.style.fontFamily = "-apple-system, BlinkMacSystemFont, system-ui, sans-serif";
    bar.style.fontSize = "12px";
    bar.style.fontWeight = "500";
    bar.style.lineHeight = "16px";
    bar.style.boxShadow = "0 4px 16px rgba(0, 0, 0, 0.32)";

    const dot = document.createElement("span");
    dot.style.width = "7px";
    dot.style.height = "7px";
    dot.style.borderRadius = "9999px";
    dot.style.backgroundColor = "#3B9EFF";
    dot.style.flexShrink = "0";

    const label = document.createElement("span");
    label.textContent = "GOAT is controlling this tab";

    const btn = document.createElement("button");
    btn.type = "button";
    btn.textContent = "Take over";
    btn.setAttribute("data-goat2-action", "take-over");
    btn.style.appearance = "none";
    btn.style.border = "1px solid rgba(255, 255, 255, 0.2)";
    btn.style.backgroundColor = "#1C1C1F";
    btn.style.color = "#F3F3F4";
    btn.style.borderRadius = "6px";
    btn.style.padding = "3px 8px";
    btn.style.fontSize = "12px";
    btn.style.fontWeight = "500";
    btn.style.cursor = "pointer";

    btn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      const fn = globalThis.__goat2ResolveYield;
      if (typeof fn === "function") fn("take_over_button");
    });

    const look = new CSSStyleSheet();
    look.replaceSync(":host { all: initial; } button:focus-visible { outline: 2px solid #3B9EFF; outline-offset: 1px; }");
    shadow.adoptedStyleSheets = [look, mode];

    bar.appendChild(dot);
    bar.appendChild(label);
    bar.appendChild(btn);
    shadow.appendChild(bar);
    rootEl.appendChild(host);
    globalThis.__goat2OverlayHost = host;

    if (typeof host.animate === "function") {
      try {
        host.animate([{ opacity: 0.01 }, { opacity: 1 }], { duration: 120, fill: "forwards" });
      } catch {
        // Ignore WAAPI failure on unusual documents.
      }
    }

    if (globalThis.__goat2FadeTimer) {
      clearTimeout(globalThis.__goat2FadeTimer);
    }
    globalThis.__goat2FadeTimer = setTimeout(() => {
      if (typeof host.animate === "function") {
        try {
          host.animate([{ opacity: 1 }, { opacity: 0.22 }], { duration: 300, fill: "forwards" });
        } catch {
          host.style.opacity = "0.22";
        }
      }
    }, ${fadeMs});

    return { mounted: true };
  })()`;
}

export function buildOverlayVisibilityScript(hidden: boolean): string {
  return `(() => {
    ${OWN_MODE}?.replaceSync(${JSON.stringify(hidden ? ":host { display: none !important; }" : "")});
    return { hidden: ${hidden ? "true" : "false"} };
  })()`;
}

export function buildOverlayRemoveScript(): string {
  return `(() => {
    if (globalThis.__goat2FadeTimer) {
      clearTimeout(globalThis.__goat2FadeTimer);
      globalThis.__goat2FadeTimer = 0;
    }
    ${REMOVE_BAR}
    return { removed: true };
  })()`;
}

interface Point {
  readonly x: number;
  readonly y: number;
}

/** Where a pointer command lands, null for keys, text and other commands. */
export function pointerTarget(method: string, params: Record<string, unknown> = {}): Point | null {
  const touch = method === "Input.dispatchTouchEvent" && Array.isArray(params["touchPoints"]) ? params["touchPoints"][0] : params;
  if (!/^Input\.(?:dispatch(?:Mouse|Drag|Touch)Event|emulateTouchFromMouseEvent)$/u.test(method) || !isRecord(touch)) return null;
  const point = { x: Number(touch["x"]), y: Number(touch["y"]) };
  return Number.isFinite(point.x) && Number.isFinite(point.y) ? point : null;
}

/** Lets a pointer command through the bar when it lands on it. The bar stays clickable for the person otherwise. */
export function buildOverlayPassScript(point: Point | null): string {
  if (point === null) return "";
  return `{
    const box = ${OWN_BAR}?.getBoundingClientRect();
    if (box && ${point.x} >= box.left && ${point.x} <= box.right && ${point.y} >= box.top && ${point.y} <= box.bottom) {
      ${OVERLAY_ASIDE_SCRIPT}
    }
  }`;
}

/** Lets everything through the bar, until the next line undoes it. */
export const OVERLAY_ASIDE_SCRIPT = `${OWN_MODE}?.replaceSync(":host { pointer-events: none !important; }");`;
export const OVERLAY_RESTORE_SCRIPT = `${OWN_MODE}?.replaceSync("");`;
