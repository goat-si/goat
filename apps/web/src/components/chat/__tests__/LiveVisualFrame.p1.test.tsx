// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { GOAT_VIZ_CHART_RUNTIME_JS } from "@goat2/client/viz-chart-runtime";
import { __resetWidgetViewportLruForTests } from "../../../timeline/widgetViewportLru.ts";
import {
  completeConfirmDialogClose,
  readConfirmDialogState,
  resetConfirmDialogForTests,
  respondToConfirmDialog,
  subscribeConfirmDialogHost,
} from "../../../confirmDialog.ts";
import { V1I18n } from "../../../i18n.tsx";
import { readLocalApi } from "~/localApi";
import { LiveVisualFrame } from "../LiveVisualFrame.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const openLinkSpy = vi.fn().mockResolvedValue(undefined);

vi.mock("~/browser/useOpenLink", () => ({
  useOpenLink: () => openLinkSpy,
}));

interface FakeChannelRecord {
  readonly posted: Array<Record<string, unknown>>;
  handler: ((event: MessageEvent) => void) | null;
  closed: boolean;
}

let cleanup: (() => void) | null = null;

function installFakeMessageChannel() {
  const channels: FakeChannelRecord[] = [];
  const original = globalThis.MessageChannel;
  class FakeMessageChannel {
    readonly record: FakeChannelRecord = { posted: [], handler: null, closed: false };
    port1 = {
      postMessage: (msg: Record<string, unknown>) => {
        this.record.posted.push(msg);
      },
      addEventListener: (type: string, fn: (ev: MessageEvent) => void) => {
        if (type === "message") this.record.handler = fn;
      },
      removeEventListener: () => {},
      start: () => {},
      close: () => {
        this.record.closed = true;
      },
    };
    port2 = {};
    constructor() {
      channels.push(this.record);
    }
  }
  vi.stubGlobal("MessageChannel", FakeMessageChannel);
  return {
    channels,
    restore: () => vi.stubGlobal("MessageChannel", original),
  };
}

function installDomShims() {
  const origRO = globalThis.ResizeObserver;
  const origGA = Element.prototype.getAnimations;
  class NoopResizeObserver implements ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: NoopResizeObserver });
  Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: () => [] });
  return () => {
    Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: origRO });
    Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: origGA });
  };
}

let restoreDomShims: (() => void) | null = null;
let confirmSpy: ReturnType<typeof vi.spyOn> | null = null;
let unsubConfirmHost: (() => void) | null = null;
const confirmPrompts: string[] = [];

beforeEach(() => {
  openLinkSpy.mockClear();
  confirmPrompts.length = 0;
  resetConfirmDialogForTests();
  Object.defineProperty(window.navigator, "userActivation", {
    configurable: true,
    value: { isActive: true, hasBeenActive: true },
  });
  unsubConfirmHost = subscribeConfirmDialogHost(() => {
    const state = readConfirmDialogState();
    if (state.status === "confirming") {
      confirmPrompts.push(state.message);
      respondToConfirmDialog(true);
      completeConfirmDialogClose();
    }
  });
  restoreDomShims = installDomShims();
  const localApi = readLocalApi();
  if (localApi) {
    confirmSpy = vi.spyOn(localApi.dialogs, "confirm").mockResolvedValue(true);
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  unsubConfirmHost?.();
  unsubConfirmHost = null;
  resetConfirmDialogForTests();
  confirmSpy?.mockRestore();
  confirmSpy = null;
  restoreDomShims?.();
  restoreDomShims = null;
  Object.defineProperty(window.navigator, "userActivation", { configurable: true, value: undefined });
  document.body.innerHTML = "";
  __resetWidgetViewportLruForTests();
  vi.useRealTimers();
});

describe("LiveVisualFrame P1-1 (fullscreen Chart.js/GoatViz runtime + handlers) & P1-3 (id switch reset)", () => {
  it("P1-1: delivers offline runtimeJs and handles open-link, follow-up, and error/fix in fullscreen dialog", async () => {
    const mc = installFakeMessageChannel();
    const onFixVisual = vi.fn();
    const onFollowUp = vi.fn();
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
      mc.restore();
    };

    const chartHtml = [
      '<script src="https://cdn.jsdelivr.net/npm/chart.js@4.4.1/dist/chart.umd.min.js"></script>',
      '<canvas id="sales"></canvas>',
      "<script>new Chart(document.getElementById('sales'), { type: 'bar', data: { labels: ['Q1'], datasets: [{ data: [42] }] } });</script>",
    ].join("\n");

    await act(async () => {
      root.render(
        createElement(
          V1I18n,
          null,
          createElement(LiveVisualFrame, {
            id: "viz-chart-fullscreen",
            html: chartHtml,
            isFinal: true,
            title: "Sales Chart",
            onFixVisual,
            onFollowUp,
          }),
        ),
      );
    });

    const inlineIframe = host.querySelector<HTMLIFrameElement>("iframe");
    expect(inlineIframe).not.toBeNull();
    await act(async () => {
      inlineIframe?.dispatchEvent(new Event("load"));
    });

    const expandBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Open full screen"]');
    expect(expandBtn).not.toBeNull();
    await act(async () => {
      expandBtn?.click();
    });
    // The overlay starts importing the fullscreen dialog in its mount effect.
    await act(async () => {
      await vi.dynamicImportSettled();
    });

    // Find the fullscreen dialog iframe (distinct from the inline iframe).
    const allIframes = Array.from(document.querySelectorAll<HTMLIFrameElement>("iframe"));
    const dialogIframe = allIframes.find((el) => el !== inlineIframe) ?? null;
    expect(dialogIframe).not.toBeNull();
    expect(dialogIframe?.getAttribute("sandbox")).toBe("allow-scripts allow-forms");
    expect(dialogIframe?.getAttribute("referrerpolicy")).toBe("no-referrer");

    const channelsBeforeDialogLoad = mc.channels.length;
    await act(async () => {
      dialogIframe?.dispatchEvent(new Event("load"));
    });
    expect(mc.channels.length).toBeGreaterThan(channelsBeforeDialogLoad);
    const dialogChannel = mc.channels.at(-1)!;

    await vi.waitFor(() => {
      const patches = dialogChannel.posted.filter((m) => m.type === "goat/patch");
      expect(patches.length).toBeGreaterThanOrEqual(1);
    });

    const finalPatch = dialogChannel.posted.filter((m) => m.type === "goat/patch").at(-1);
    expect(finalPatch?.isFinal).toBe(true);
    expect(String(finalPatch?.html ?? "")).not.toContain("cdn.jsdelivr.net");
    expect(String(finalPatch?.html ?? "")).toContain("new Chart(");
    expect(finalPatch?.runtimeJs).toBe(GOAT_VIZ_CHART_RUNTIME_JS);

    // Without activeElement focus on the dialog iframe, link/follow-up messages MUST be dropped.
    await act(async () => {
      dialogChannel.handler?.(
        new MessageEvent("message", {
          data: { type: "goat/open-link", href: "https://example.com/blocked", metaKey: false, ctrlKey: false },
        }),
      );
      dialogChannel.handler?.(
        new MessageEvent("message", {
          data: { type: "goat/follow-up", prompt: "Should be ignored", title: "Ignored" },
        }),
      );
    });
    expect(openLinkSpy).not.toHaveBeenCalled();
    expect(onFollowUp).not.toHaveBeenCalled();

    // With dialogIframe focused (user-active), open-link requires explicit confirmation and follow-up works.
    dialogIframe!.tabIndex = 0;
    dialogIframe!.focus();
    expect(document.activeElement).toBe(dialogIframe);

    await act(async () => {
      dialogChannel.handler?.(
        new MessageEvent("message", {
          data: { type: "goat/open-link", href: "https://example.com/docs", metaKey: false, ctrlKey: false },
        }),
      );
      dialogChannel.handler?.(
        new MessageEvent("message", {
          data: { type: "goat/follow-up", prompt: "Drill into Q1", title: "Sales Chart" },
        }),
      );
      await Promise.resolve();
    });
    expect(confirmSpy).toHaveBeenCalledTimes(1);
    expect(confirmSpy?.mock.calls[0]?.[0]).toContain("https://example.com/docs");
    expect(openLinkSpy).toHaveBeenCalledTimes(1);
    expect(openLinkSpy.mock.calls[0]?.[0]).toBe("https://example.com/docs");
    expect(confirmPrompts).toHaveLength(1);
    expect(confirmPrompts[0]).toContain("Drill into Q1");
    expect(onFollowUp).toHaveBeenCalledTimes(1);
    expect(onFollowUp).toHaveBeenCalledWith({ prompt: "Drill into Q1", title: "Sales Chart" });

    // Fullscreen goat/error surfaces error banner & 1-click Fix visual.
    await act(async () => {
      dialogChannel.handler?.(
        new MessageEvent("message", {
          data: { type: "goat/error", kind: "runtime", message: "Chart canvas error", line: 9 },
        }),
      );
    });
    const dialogRoot = dialogIframe!.closest('[role="dialog"]') ?? document.body;
    const errorBanner = dialogRoot.querySelector<HTMLElement>('[data-visual-error-banner="true"]');
    expect(errorBanner).not.toBeNull();
    expect(errorBanner?.textContent).toContain("Chart canvas error");

    const fixBtn = Array.from(errorBanner?.querySelectorAll("button") ?? []).find((b) =>
      b.textContent?.includes("Fix visual"),
    );
    expect(fixBtn).toBeDefined();
    await act(async () => {
      fixBtn?.click();
    });
    expect(onFixVisual).toHaveBeenCalledTimes(1);
    expect(onFixVisual.mock.calls[0]?.[0]).toMatchObject({
      id: "viz-chart-fullscreen",
      message: "Chart canvas error",
      line: 9,
    });
  });

  it("P1-3: resets loadCountRef and stale error state when props.id changes instead of falsely reporting Navigation blocked", async () => {
    const mc = installFakeMessageChannel();
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
      mc.restore();
    };

    await act(async () => {
      root.render(
        createElement(LiveVisualFrame, {
          id: "viz-alpha",
          html: "<div>Alpha</div>",
          isFinal: true,
          title: "Alpha",
        }),
      );
    });

    const iframeAlpha = host.querySelector<HTMLIFrameElement>("iframe");
    expect(iframeAlpha).not.toBeNull();
    await act(async () => {
      iframeAlpha?.dispatchEvent(new Event("load"));
    });
    expect(mc.channels).toHaveLength(1);
    expect(host.querySelector('[data-visual-error-banner="true"]')).toBeNull();

    // Switch props.id on the same mounted LiveVisualFrame instance.
    await act(async () => {
      root.render(
        createElement(LiveVisualFrame, {
          id: "viz-beta",
          html: "<div>Beta</div>",
          isFinal: true,
          title: "Beta",
        }),
      );
    });

    const iframeBeta = host.querySelector<HTMLIFrameElement>("iframe");
    expect(iframeBeta).not.toBeNull();
    expect(iframeBeta).not.toBe(iframeAlpha);
    expect(mc.channels[0]?.closed).toBe(true);

    // First load on the new iframe MUST establish a fresh MessageChannel without "Navigation blocked".
    await act(async () => {
      iframeBeta?.dispatchEvent(new Event("load"));
    });
    expect(host.querySelector('[data-visual-error-banner="true"]')).toBeNull();
    expect(mc.channels).toHaveLength(2);
    const betaPatch = mc.channels[1]?.posted.find((m) => m.type === "goat/patch");
    expect(String(betaPatch?.html ?? "")).toContain("Beta");

    // A genuine 2nd load on viz-beta's own iframe MUST still revoke the port and block navigation.
    await act(async () => {
      iframeBeta?.dispatchEvent(new Event("load"));
    });
    expect(mc.channels[1]?.closed).toBe(true);
    expect(host.querySelector('[data-visual-error-banner="true"]')?.textContent?.toLowerCase()).toContain(
      "navigation",
    );
  });
});
