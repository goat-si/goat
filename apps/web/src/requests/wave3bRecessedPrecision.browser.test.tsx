// Chromium computed-style proofs for GOAT 2 Recessed Precision Wave 3B:
// verifies INV-06 (zero default backdrop-filter), INV-07 (>= 12px computed floor even at 14px root),
// INV-02 (zero 2px left warning stripe on CodeCellApprovalContext), and Stop-button hover contrast >= 4.5:1.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { BrowserFindBar } from "../browser/BrowserFindBar.tsx";
import { BrowserPermissionDock, resetBrowserPermissionsStoreForTests } from "../browser/BrowserPermissionDock.tsx";
import type { Goat2PreviewPermissionsBridge } from "../components/preview/previewBridge.ts";
import { PreviewSessionCards, type PreviewCard } from "../preview-sessions/PreviewSessionStack.tsx";
import { CodeCellApprovalContext } from "./CodeCellApprovalContext.tsx";

let root: Root | null = null;
let host: HTMLDivElement | null = null;
let prevRootFontSize = "";

function mount(node: React.ReactNode): HTMLDivElement {
  prevRootFontSize = document.documentElement.style.fontSize;
  document.documentElement.style.fontSize = "14px";
  const container = document.createElement("div");
  container.setAttribute("data-v1", "");
  document.body.appendChild(container);
  host = container;
  root = createRoot(container);
  act(() => {
    root!.render(node);
  });
  return container;
}

function parseOpaqueRgb(color: string): [number, number, number] {
  const srgb = color.match(/color\(srgb\s+([\d.]+)\s+([\d.]+)\s+([\d.]+)(?:\s*\/\s*([\d.]+))?\s*\)/);
  if (srgb) {
    const alpha = srgb[4] === undefined ? 1 : Number(srgb[4]);
    if (alpha < 0.99) throw new Error(`Expected opaque color (alpha >= 0.99), got: ${color}`);
    return [Number(srgb[1]) * 255, Number(srgb[2]) * 255, Number(srgb[3]) * 255];
  }
  const match = color.match(/rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)(?:[\s,/]+([\d.]+))?\s*\)/);
  if (!match) throw new Error(`Expected rgb()/rgba()/color(srgb ...) color, got: ${color}`);
  const alpha = match[4] === undefined ? 1 : Number(match[4]);
  if (alpha < 0.99) throw new Error(`Expected opaque color (alpha >= 0.99), got: ${color}`);
  return [Number(match[1]), Number(match[2]), Number(match[3])];
}

function relativeLuminance([r, g, b]: [number, number, number]): number {
  const channel = (v: number) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
}

function contrastRatio(a: string, b: string): number {
  const l1 = relativeLuminance(parseOpaqueRgb(a));
  const l2 = relativeLuminance(parseOpaqueRgb(b));
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

afterEach(() => {
  if (root) {
    act(() => root!.unmount());
    root = null;
  }
  if (host) {
    host.remove();
    host = null;
  }
  document.documentElement.style.fontSize = prevRootFontSize;
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-dark-brightness");
  document.documentElement.style.removeProperty("--dark-lift");
  resetBrowserPermissionsStoreForTests();
});

describe("Wave 3B Chromium computed-style invariants", () => {
  it("keeps BrowserPermissionDock and BrowserFindBar opaque with >= 12px computed typography at 12px, 14px, and 16px root", async () => {
    const bridge: Goat2PreviewPermissionsBridge = {
      listPending: () =>
        Promise.resolve([
          {
            requestId: "req-1",
            kind: "media",
            origin: "https://example.com",
            message: "Allow camera access?",
            detail: "camera-device-0",
            choices: ["allow-once", "block"],
            webContentsId: 1,
            createdAt: 1,
          },
          {
            requestId: "req-2",
            kind: "geolocation",
            origin: "https://example.org",
            message: "Allow location access?",
            choices: ["block"],
            webContentsId: 1,
            createdAt: 2,
          },
        ]),
      onRequest: () => () => {},
      onSettled: () => () => {},
      respond: () => Promise.resolve(true),
    };
    const dom = mount(
      <>
        <BrowserPermissionDock bridge={bridge} />
        <BrowserFindBar runtimeTabId="tab-1" open focusNonce={1} onClose={() => {}} />
      </>,
    );
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    const dock = dom.querySelector<HTMLElement>("[data-browser-permission-dock]");
    expect(dock).not.toBeNull();
    expect(getComputedStyle(dock!).backdropFilter).toBe("none");
    parseOpaqueRgb(getComputedStyle(dock!).backgroundColor);

    const findBar = dom.querySelector<HTMLElement>("[data-browser-find-bar]");
    expect(findBar).not.toBeNull();
    expect(getComputedStyle(findBar!).backdropFilter).toBe("none");
    parseOpaqueRgb(getComputedStyle(findBar!).backgroundColor);

    const queueCount = dom.querySelector<HTMLElement>("[data-permission-queue-count]");
    const findInput = dom.querySelector<HTMLInputElement>("[data-browser-find-input]");
    expect(queueCount).not.toBeNull();
    expect(findInput).not.toBeNull();

    for (const rootPx of ["12px", "14px", "16px"]) {
      document.documentElement.style.fontSize = rootPx;
      expect(parseFloat(getComputedStyle(queueCount!).fontSize), `queueCount @ ${rootPx}`).toBeGreaterThanOrEqual(12);
      expect(parseFloat(getComputedStyle(findInput!).fontSize), `findInput @ ${rootPx}`).toBeGreaterThanOrEqual(12);
    }
  });

  it("keeps CodeCellApprovalContext blocked line >= 12px with zero left warning stripe", async () => {
    const dom = mount(
      <CodeCellApprovalContext
        threadId="t-1"
        meta={{
          cellId: "c-1",
          lineageId: "l-1",
          blockedStep: 0,
          blockedPath: "worktree.remove",
          blockedLine: 2,
          blockedArgsSummary: '{"payload":"aaaa… (truncated)',
          scriptBlobId: "blob-1",
        }}
        fetchScript={() => Promise.resolve("const a = 1;\nawait goat.call('worktree.remove', {});")}
      />,
    );
    const toggle = dom.querySelector<HTMLButtonElement>("[data-code-cell-script-toggle]")!;
    await act(async () => {
      toggle.click();
      await Promise.resolve();
    });

    const truncated = dom.querySelector<HTMLElement>("[data-code-cell-args-truncated]")!;
    expect(parseFloat(getComputedStyle(truncated).fontSize)).toBeGreaterThanOrEqual(12);

    const blockedLine = dom.querySelector<HTMLElement>('[data-blocked-line="true"]')!;
    expect(parseFloat(getComputedStyle(blockedLine).fontSize)).toBeGreaterThanOrEqual(12);
    expect(getComputedStyle(blockedLine).borderLeftWidth).toBe("1px");
    expect(dom.querySelector("[data-code-cell-warning-badge]")).not.toBeNull();
  });

  it("maintains >= 4.5:1 Stop-button destructive hover contrast in both Light and Dark themes", () => {
    const card: PreviewCard = {
      id: "card-1",
      threadId: "t-1",
      target: "Notes",
      thread: "Work",
      status: "working",
      kind: "desktop",
    };
    const dom = mount(
      <PreviewSessionCards
        cards={[card]}
        stopped={false}
        onStop={() => {}}
        onTakeOver={() => {}}
        onResume={() => {}}
      />,
    );
    const stopBtn = dom.querySelector<HTMLButtonElement>('button[aria-label="Stop"]')!;
    expect(stopBtn.className).toContain("hover:bg-destructive");
    expect(stopBtn.className).toContain("hover:text-primary-foreground");
    expect(stopBtn.className).not.toContain("hover:text-foreground");

    // Verify the exact token pair (--destructive bg vs --primary-foreground fg) passes WCAG AA in Light & Dark modes.
    for (const mode of [
      { dark: false, lift: null },
      { dark: true, lift: null },
      { dark: true, lift: "50%" },
      { dark: true, lift: "100%" },
    ]) {
      document.documentElement.classList.toggle("dark", mode.dark);
      if (mode.lift) {
        document.documentElement.setAttribute("data-dark-brightness", mode.lift);
        document.documentElement.style.setProperty("--dark-lift", mode.lift);
      } else {
        document.documentElement.removeAttribute("data-dark-brightness");
        document.documentElement.style.removeProperty("--dark-lift");
      }
      const probe = document.createElement("div");
      probe.className = "bg-destructive text-primary-foreground";
      dom.appendChild(probe);
      const style = getComputedStyle(probe);
      const ratio = contrastRatio(style.backgroundColor, style.color);
      probe.remove();
      expect(ratio, `dark=${mode.dark} lift=${mode.lift} destructive hover contrast`).toBeGreaterThanOrEqual(4.5);
    }
  });
});
