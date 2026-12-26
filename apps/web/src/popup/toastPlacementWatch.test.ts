// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { watchToastPlacement } from "./toastPlacement.ts";

describe("watchToastPlacement MutationObserver filtering & hidden guard (P1)", () => {
  afterEach(() => {
    document.body.replaceChildren();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("ignores streaming DOM mutations inside [data-main-well] and [data-slot=toast-viewport], reacts to landmark changes, and pauses when hidden", async () => {
    const queued: FrameRequestCallback[] = [];
    vi.spyOn(globalThis, "requestAnimationFrame").mockImplementation((cb) => {
      queued.push(cb);
      return queued.length;
    });
    vi.spyOn(globalThis, "cancelAnimationFrame").mockImplementation(() => {});
    vi.stubGlobal("ResizeObserver", class {
      observe() {}
      unobserve() {}
      disconnect() {}
    });

    const well = document.createElement("div");
    well.setAttribute("data-main-well", "");
    well.getBoundingClientRect = () => ({ left: 0, top: 40, right: 1200, bottom: 800, width: 1200, height: 760, x: 0, y: 40, toJSON() {} });
    const viewport = document.createElement("div");
    viewport.setAttribute("data-slot", "toast-viewport");
    const tabs = document.createElement("div");
    tabs.setAttribute("data-bot-chat-tabs", "");
    tabs.getBoundingClientRect = () => ({ left: 0, top: 40, right: 1200, bottom: 40, width: 1200, height: 0, x: 0, y: 40, toJSON() {} });
    well.append(tabs);
    document.body.append(well, viewport);

    const report = vi.fn();
    const stop = watchToastPlacement(report);
    try {
      expect(report).toHaveBeenCalledTimes(1);
      report.mockClear();
      queued.length = 0;

      // Streaming text inside [data-main-well] must NOT schedule rAF.
      const streamContainer = document.createElement("div");
      well.append(streamContainer);
      for (let i = 0; i < 10; i += 1) {
        const span = document.createElement("span");
        span.textContent = `word-${i}`;
        streamContainer.append(span);
      }
      // Mutations inside toast viewport must NOT schedule rAF.
      viewport.append(document.createElement("div"));
      await Promise.resolve();
      expect(queued).toHaveLength(0);

      // Non-layout transitionend (opacity) must NOT schedule rAF.
      const opacityEvent = new Event("transitionend", { bubbles: true });
      Object.defineProperty(opacityEvent, "propertyName", { value: "opacity" });
      well.dispatchEvent(opacityEvent);
      expect(queued).toHaveLength(0);

      // Child added inside a mounted 0-height STRIP landmark MUST schedule rAF!
      tabs.append(document.createElement("button"));
      await Promise.resolve();
      expect(queued).toHaveLength(1);
      queued.shift()?.(16);
      expect(report).toHaveBeenCalledTimes(1);
      report.mockClear();

      // When document is hidden, a landmark mutation does not measure until visibility returns.
      let hidden = true;
      vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
      const card = document.createElement("div");
      card.setAttribute("data-thread-details-card", "");
      card.getBoundingClientRect = () => ({ left: 900, top: 48, right: 1180, bottom: 300, width: 280, height: 252, x: 900, y: 48, toJSON() {} });
      well.append(card);
      await Promise.resolve();
      while (queued.length > 0) queued.shift()?.(32);
      expect(report).not.toHaveBeenCalled();

      hidden = false;
      document.dispatchEvent(new Event("visibilitychange"));
      expect(queued).toHaveLength(1);
      queued.shift()?.(48);
      expect(report).toHaveBeenCalledTimes(1);
    } finally {
      stop();
    }
  });
});
