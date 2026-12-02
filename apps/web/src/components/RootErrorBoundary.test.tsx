// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { RootErrorBoundary } from "./RootErrorBoundary.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

describe("RootErrorBoundary and index.html external font hygiene", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    setWebLocaleForTest(null);
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    setWebLocaleForTest(null);
    vi.restoreAllMocks();
  });

  it("catches render crashes, exposes Reload / Try again / Copy error details, and recovers cleanly", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const onReload = vi.fn();
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    let shouldThrow = true;
    function UnstableChild() {
      if (shouldThrow) {
        throw new Error("Simulated render crash");
      }
      return createElement("div", { "data-recovered": "true" }, "Workspace healthy");
    }

    act(() => {
      root.render(
        createElement(RootErrorBoundary, { onReload }, createElement(UnstableChild)),
      );
    });

    const alert = container.querySelector<HTMLElement>('[role="alert"][data-root-error-boundary]');
    expect(alert).not.toBeNull();
    expect(alert?.textContent).toContain("Something went wrong");
    expect(container.querySelector("[data-error-boundary-details]")?.textContent).toContain(
      "Simulated render crash",
    );

    // Reload button triggers reload callback.
    const reloadBtn = container.querySelector<HTMLButtonElement>("[data-error-boundary-reload]")!;
    act(() => reloadBtn.click());
    expect(onReload).toHaveBeenCalledTimes(1);

    // Copy details writes error summary to clipboard and updates button copy.
    const copyBtn = container.querySelector<HTMLButtonElement>("[data-error-boundary-copy]")!;
    await act(async () => {
      copyBtn.click();
      await Promise.resolve();
    });
    expect(writeText).toHaveBeenCalledWith(expect.stringContaining("Simulated render crash"));
    expect(copyBtn.textContent).toContain("Copied details");

    // Try again resets the boundary and renders recovered children.
    shouldThrow = false;
    const retryBtn = container.querySelector<HTMLButtonElement>("[data-error-boundary-retry]")!;
    act(() => retryBtn.click());
    expect(container.querySelector('[data-recovered="true"]')?.textContent).toBe("Workspace healthy");
    expect(container.querySelector("[data-root-error-boundary]")).toBeNull();
  });

  it("removes external Google Fonts network leaks from apps/web/index.html", () => {
    const html = readFileSync(resolve(__dirname, "../../index.html"), "utf8");
    expect(html).not.toContain("fonts.googleapis.com");
    expect(html).not.toContain("fonts.gstatic.com");
  });
});
