// G32 (owner 2026-12-01): below 980 px the right panel is v1's RightPanelSheet. In v1 the sheet portals to <body> at
// z-sheet 46 and the browser surface slot lifts the tab's webview to 47 (BrowserSurfaceSlot.tsx:51-57, v1 index.css:133-136),
// so the page shows inside the sheet. GOAT 2's shared v1 portal root is its own stacking context at z 1000, so a sheet inside
// it covered the webview; the sheet now portals into a body-level root that makes no stacking context.
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";

// The desktop preview bridge, inert: calls resolve, subscriptions return their unsubscribe.
const call = async () => undefined;
const subscribe = () => () => undefined;
const calls = (names: string[]) => Object.fromEntries(names.map((name) => [name, name.startsWith("on") ? subscribe : call]));
const fakePreview = Object.freeze({
  ...calls(["setForwardedShortcuts", "createTab", "closeTab", "registerWebview", "navigate", "goBack", "goForward", "refresh", "stopLoading", "zoomIn", "zoomOut", "resetZoom", "setZoomFactor", "hardReload", "setAudioMuted", "openDevTools", "onStateChange", "onOpenLink", "onAgentTab"]),
  getPreviewConfig: async () => ({ partition: "persist:goat2-browser", webPreferences: "sandbox=yes" }),
  recording: calls(["startScreencast", "stopScreencast", "save", "onInput", "onPrivate"]),
});
(window as unknown as { goat2Desktop: unknown }).goat2Desktop = Object.freeze({ platform: "darwin", preview: fakePreview });

const { useRightPanelStore } = await import("../../../rightPanelStore");
const { V1Boundary } = await import("../../V1Boundary");
const { rightPanelThreadRef, V1ThreadRightPanel } = await import("../rightPanel/V1ThreadRightPanel");
const { Goat2BrowserHost } = await import("./Goat2BrowserHost");

const THREAD = "g32-browser-sheet";
const ref = rightPanelThreadRef(THREAD);
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useRightPanelStore.getState().removeThread(ref);
});

for (const width of [700, 960]) {
  it(`shows the page above the right panel sheet at ${width} px, as v1 does`, async () => {
    await page.viewport(width, 800);
    useRightPanelStore.getState().openBrowser(ref, null);
    const row = document.createElement("div");
    row.style.cssText = "display:flex;width:100%;height:800px";
    document.body.append(row);
    const root = createRoot(row);
    cleanups.push(() => {
      root.unmount();
      row.remove();
    });
    root.render(
      <V1Boundary style={{ display: "flex", flex: "1 1 0%", height: "100%", minWidth: 0 }}>
        <Goat2BrowserHost />
        <V1ThreadRightPanel threadId={THREAD} cwd="/tmp/g32" container={row} />
      </V1Boundary>,
    );
    await expect.poll(() => document.querySelector('[data-slot="sheet-popup"]')).not.toBeNull();
    await expect.poll(() => document.querySelector("[data-preview-url-input]")).not.toBeNull();
    await userEvent.fill(document.querySelector<HTMLInputElement>("[data-preview-url-input]")!, "example.com");
    await userEvent.keyboard("{Enter}");
    const webview = () => document.querySelector<HTMLElement>("webview");
    await expect.poll(webview).not.toBeNull();
    // The slot is inside the sheet; its webview is placed over it and must be the topmost element there (the lifted
    // overlay above it lets the pointer through).
    const slot = document.querySelector<HTMLElement>("[data-browser-surface-slot]")!;
    expect(slot.closest('[data-slot="sheet-popup"]')).not.toBeNull();
    await expect
      .poll(() => {
        const rect = slot.getBoundingClientRect();
        const hit = document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2);
        return hit !== null && webview()!.parentElement!.parentElement!.contains(hit) ? "webview" : hit?.hasAttribute("data-browser-surface-overlay")
            ? "overlay (takes the pointer)"
            : (hit?.closest("[data-slot]")?.getAttribute("data-slot") ?? hit?.tagName);
      })
      .toBe("webview");
    // The sheet sits at body level outside the shared v1 portal root, whose z-index 1000 would outrank the webview.
    const sheetRoot = document.querySelector('[data-slot="sheet-viewport"]')!.closest("body > *")!;
    expect(sheetRoot.hasAttribute("data-v1")).toBe(true);
    expect(sheetRoot.hasAttribute("data-v1-portal")).toBe(false);
    expect(getComputedStyle(sheetRoot).display).toBe("contents");
  });
}
