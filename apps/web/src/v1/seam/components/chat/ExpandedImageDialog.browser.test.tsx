import { createElement, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "../../../../app.css";
import "../../../index.css";
import "../../v1-entry.css";
import { V1I18n } from "../../goat2/i18n.tsx";
import { ExpandedImageDialog } from "./ExpandedImageDialog.tsx";
import type { ExpandedImagePreview } from "./ExpandedImagePreview.tsx";

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-theme");
});

function makeRasterPng(width: number, height: number, title: string, accent: string, bg: string): string {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d");
  if (!ctx) return "";
  ctx.fillStyle = bg;
  ctx.fillRect(0, 0, width, height);
  ctx.fillStyle = accent;
  ctx.fillRect(40, 40, width - 80, 64);
  ctx.fillStyle = "#ffffff";
  ctx.font = "bold 28px system-ui, sans-serif";
  ctx.fillText(title, 64, 82);
  ctx.strokeStyle = accent;
  ctx.lineWidth = 4;
  ctx.strokeRect(40, 130, width - 80, height - 170);
  // Draw sample chart bars so zoom/crispness is easy to visually verify.
  const bars = [0.42, 0.78, 0.55, 0.91, 0.64, 0.83];
  const areaW = width - 160;
  const areaH = height - 250;
  bars.forEach((ratio, idx) => {
    const bw = Math.floor(areaW / bars.length) - 24;
    const bh = Math.floor(areaH * ratio);
    const x = 80 + idx * (bw + 24);
    const y = height - 80 - bh;
    ctx.fillStyle = idx % 2 === 0 ? accent : "#64748b";
    ctx.fillRect(x, y, bw, bh);
  });
  return canvas.toDataURL("image/png");
}

function flushFrames(): Promise<void> {
  return new Promise((resolve) => {
    requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(resolve, 120)));
  });
}

describe("ExpandedImageDialog real browser layout & visual audit (S1)", () => {
  it.each([
    { label: "desktop-light", width: 1280, height: 800, dark: false },
    { label: "desktop-dark", width: 1280, height: 800, dark: true },
    { label: "phone-light", width: 390, height: 844, dark: false },
    { label: "phone-dark", width: 390, height: 844, dark: true },
  ] as const)("renders lightbox cleanly at $label without overflow and zooms interactively", async ({ label, width, height, dark }) => {
    await page.viewport(width, height);
    document.documentElement.classList.toggle("dark", dark);
    document.documentElement.setAttribute("data-theme", dark ? "dark" : "light");

    const preview: ExpandedImagePreview = {
      images: [
        {
          src: makeRasterPng(1200, 760, "Latency Dashboard (1200x760)", "#0169CC", dark ? "#18181b" : "#f4f4f5"),
          name: "latency-dashboard-capture.png",
        },
        {
          src: makeRasterPng(540, 900, "Mobile Preview (540x900)", "#2563eb", dark ? "#111827" : "#eef2ff"),
          name: "mobile-preview-portrait.png",
        },
        {
          src: makeRasterPng(960, 540, "Build Diff Summary (960x540)", "#0f766e", dark ? "#0f172a" : "#f0fdfa"),
          name: "build-diff-summary.png",
        },
      ],
      index: 0,
    };

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    root.render(
      createElement(
        V1I18n,
        null,
        createElement(ExpandedImageDialog, { preview, onClose: vi.fn() }),
      ),
    );
    cleanup = () => {
      root.unmount();
      host.remove();
    };

    await flushFrames();

    const dialog = document.querySelector<HTMLElement>("[data-expanded-image-dialog]");
    expect(dialog).not.toBeNull();
    const card = dialog?.firstElementChild as HTMLElement | null;
    expect(card).not.toBeNull();
    const header = card?.firstElementChild as HTMLElement | null;
    expect(header).not.toBeNull();
    expect(header!.scrollWidth).toBeLessThanOrEqual(header!.clientWidth + 2);

    const img = dialog?.querySelector<HTMLImageElement>("[data-zoomable-image] img");
    expect(img).not.toBeNull();
    const initialWidth = img!.getBoundingClientRect().width;
    expect(initialWidth).toBeGreaterThan(120);

    await page.screenshot({ path: `../../../../../../../.vitest/s1-lightbox-${label}.png` });

    // Verify interactive zoom scales image width upward
    const zoomInBtn = dialog?.querySelector<HTMLButtonElement>('button[aria-label="Zoom in"]');
    expect(zoomInBtn).not.toBeNull();
    zoomInBtn!.click();
    await flushFrames();
    const zoomedWidth = img!.getBoundingClientRect().width;
    expect(zoomedWidth).toBeGreaterThan(initialWidth * 1.3);
    expect(dialog?.querySelector("[data-expanded-image-zoom-label]")?.textContent).toBe("150%");

    // Verify Next button steps to portrait image 2 / 3
    const nextBtn = dialog?.querySelector<HTMLButtonElement>('button[aria-label="Next image"]');
    expect(nextBtn).not.toBeNull();
    nextBtn!.click();
    await flushFrames();
    expect(dialog?.querySelector("[data-expanded-image-counter]")?.textContent).toBe("2 / 3");
    const tabs = dialog?.querySelectorAll('[data-expanded-image-strip] [role="tab"]');
    expect(tabs?.[1]?.getAttribute("aria-selected")).toBe("true");
  });
});

describe("ExpandedImageDialog focus return", () => {
  it("returns focus to the control that opened the preview when it closes", async () => {
    const preview: ExpandedImagePreview = {
      images: [{ src: makeRasterPng(320, 200, "Focus return", "#0169CC", "#f4f4f5"), name: "focus-return.png" }],
      index: 0,
    };
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    function Harness() {
      const [open, setOpen] = useState(false);
      return createElement(
        V1I18n,
        null,
        createElement("button", { type: "button", "data-opener": "", onClick: () => setOpen(true) }, "Open image"),
        createElement(ExpandedImageDialog, { preview: open ? preview : null, onClose: () => setOpen(false) }),
      );
    }
    root.render(createElement(Harness));
    cleanup = () => {
      root.unmount();
      host.remove();
    };
    await flushFrames();
    const opener = document.querySelector<HTMLButtonElement>("[data-opener]");
    expect(opener).not.toBeNull();
    opener!.focus();
    opener!.click();
    await flushFrames();
    const dialog = document.querySelector<HTMLElement>("[data-expanded-image-dialog]");
    expect(dialog).not.toBeNull();
    // The dialog takes focus while it is open.
    expect(document.activeElement).not.toBe(opener);
    const close = dialog!.querySelector<HTMLButtonElement>('button[aria-label="Close preview"]');
    expect(close).not.toBeNull();
    close!.click();
    await flushFrames();
    expect(document.querySelector("[data-expanded-image-dialog]")).toBeNull();
    expect(document.activeElement).toBe(opener);
  });
});
