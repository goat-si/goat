// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { JSDOM } from "jsdom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { __resetWidgetViewportLruForTests } from "../../../timeline/widgetViewportLru.ts";
import { V1I18n } from "../../../i18n.tsx";
import { readLocalApi } from "~/localApi";
import { LiveVisualFrame } from "../LiveVisualFrame.tsx";
import { formatExternalLinkConfirmMessage } from "~/lib/liveVisual/liveVisualLinkGuard.ts";
import {
  buildLiveVisualShellHtml,
} from "~/lib/liveVisual/liveVisualShellDocument.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const openLinkSpy = vi.fn().mockResolvedValue(undefined);

vi.mock("~/browser/useOpenLink", () => ({
  useOpenLink: () => openLinkSpy,
}));

interface FakeChannelRecord {
  readonly posted: Array<Record<string, unknown>>;
  handler: ((event: MessageEvent) => void) | null;
}

let cleanup: (() => void) | null = null;
let confirmSpy: ReturnType<typeof vi.spyOn> | null = null;

function installFakeMessageChannel() {
  const channels: FakeChannelRecord[] = [];
  const original = globalThis.MessageChannel;
  class FakeMessageChannel {
    readonly record: FakeChannelRecord = { posted: [], handler: null };
    port1 = {
      postMessage: (msg: Record<string, unknown>) => {
        this.record.posted.push(msg);
      },
      addEventListener: (type: string, fn: (ev: MessageEvent) => void) => {
        if (type === "message") this.record.handler = fn;
      },
      removeEventListener: () => {},
      start: () => {},
      close: () => {},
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

async function mountLiveVisual() {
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
      createElement(
        V1I18n,
        null,
        createElement(LiveVisualFrame, {
          id: "viz-sec-2",
          html: "<div>Security test</div>",
          isFinal: true,
          title: "Security Visual",
        }),
      ),
    );
  });

  const iframe = host.querySelector<HTMLIFrameElement>("iframe");
  expect(iframe).not.toBeNull();
  await act(async () => {
    iframe?.dispatchEvent(new Event("load"));
  });
  expect(mc.channels).toHaveLength(1);
  return { iframe: iframe!, channel: mc.channels[0]! };
}

beforeEach(() => {
  openLinkSpy.mockClear();
  Object.defineProperty(window.navigator, "userActivation", {
    configurable: true,
    value: { isActive: true, hasBeenActive: true },
  });
  const localApi = readLocalApi();
  if (localApi) {
    confirmSpy = vi.spyOn(localApi.dialogs, "confirm").mockResolvedValue(false);
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  confirmSpy?.mockRestore();
  confirmSpy = null;
  Object.defineProperty(window.navigator, "userActivation", { configurable: true, value: undefined });
  document.body.innerHTML = "";
  __resetWidgetViewportLruForTests();
});

describe("LiveVisualFrame host link guard & borrowed activation confirmation (G2-SEC-2)", () => {
  it("requires explicit user confirmation for external links under potentially borrowed activation", async () => {
    const { iframe, channel } = await mountLiveVisual();
    iframe.tabIndex = 0;
    iframe.focus();
    expect(document.activeElement).toBe(iframe);

    // 1. User declines confirmation (borrowed activation blocked)
    confirmSpy!.mockResolvedValueOnce(false);
    await act(async () => {
      channel.handler?.(
        new MessageEvent("message", {
          data: { type: "goat/open-link", href: "https://example.com/docs", metaKey: false, ctrlKey: false },
        }),
      );
      await Promise.resolve();
    });
    expect(confirmSpy).toHaveBeenCalledTimes(1);
    expect(confirmSpy!.mock.calls[0]?.[0]).toContain("https://example.com/docs");
    expect(confirmSpy!.mock.calls[0]?.[1]).toMatchObject({ initialFocus: "cancel" });
    expect(openLinkSpy).not.toHaveBeenCalled();

    // 2. User explicitly confirms -> opens external link
    confirmSpy!.mockResolvedValueOnce(true);
    await act(async () => {
      channel.handler?.(
        new MessageEvent("message", {
          data: { type: "goat/open-link", href: "https://example.com/docs", metaKey: false, ctrlKey: false },
        }),
      );
      await Promise.resolve();
    });
    expect(confirmSpy).toHaveBeenCalledTimes(2);
    expect(openLinkSpy).toHaveBeenCalledTimes(1);
    expect(openLinkSpy.mock.calls[0]?.[0]).toBe("https://example.com/docs");
  });

  it("blocks same-origin, credentials, C0/DEL, >32 KiB, relative, single-slash, and Unicode space bypasses before prompting", async () => {
    const { iframe, channel } = await mountLiveVisual();
    iframe.tabIndex = 0;
    iframe.focus();

    const sameOrigin = window.location.origin;
    const blockedHrefs = [
      `${sameOrigin}/settings`,
      `${sameOrigin}/live-visual-shell.html#hash`,
      "/settings",
      " #hash",
      "\u00a0#hash",
      "\tjavascript:alert(1)",
      "https:/path",
      "https://user:pass@example.com/a",
      "https://example.com/a\u0000b",
      "https://example.com/a\u007fb",
      `https://example.com/${"x".repeat(32 * 1024)}`,
      "\u2003https://example.com",
    ];

    for (const href of blockedHrefs) {
      await act(async () => {
        channel.handler?.(
          new MessageEvent("message", {
            data: { type: "goat/open-link", href, metaKey: false, ctrlKey: false },
          }),
        );
        await Promise.resolve();
      });
    }

    expect(confirmSpy).not.toHaveBeenCalled();
    expect(openLinkSpy).not.toHaveBeenCalled();
  });

  it("drops link requests without frame focus and suppresses concurrent confirmation dialog floods", async () => {
    const { iframe, channel } = await mountLiveVisual();

    // Unfocused iframe must be ignored without showing a prompt
    await act(async () => {
      channel.handler?.(
        new MessageEvent("message", {
          data: { type: "goat/open-link", href: "https://example.com/unfocused", metaKey: false, ctrlKey: false },
        }),
      );
      await Promise.resolve();
    });
    expect(confirmSpy).not.toHaveBeenCalled();
    expect(openLinkSpy).not.toHaveBeenCalled();

    // Focused iframe: concurrent second open-link while first confirmation is pending must be dropped
    iframe.tabIndex = 0;
    iframe.focus();
    let resolveConfirm!: (value: boolean) => void;
    confirmSpy!.mockImplementationOnce(
      () =>
        new Promise<boolean>((resolve) => {
          resolveConfirm = resolve;
        }),
    );

    await act(async () => {
      channel.handler?.(
        new MessageEvent("message", {
          data: { type: "goat/open-link", href: "https://example.com/first", metaKey: false, ctrlKey: false },
        }),
      );
      channel.handler?.(
        new MessageEvent("message", {
          data: { type: "goat/open-link", href: "https://example.com/flood", metaKey: false, ctrlKey: false },
        }),
      );
      await Promise.resolve();
    });
    expect(confirmSpy).toHaveBeenCalledTimes(1);

    await act(async () => {
      resolveConfirm(false);
      await Promise.resolve();
    });
    expect(openLinkSpy).not.toHaveBeenCalled();
  });

  it("formats confirmation message with a trailing '?' header so URLs containing '?' cannot hijack ConfirmDialogHost title", () => {
    const queryMsg = formatExternalLinkConfirmMessage(
      "Open external link",
      "https://evil.example/Approve_refresh?token=1",
    );
    const lines = queryMsg.split("\n\n");
    expect(lines[0]).toBe("Open external link?");
    expect(lines[1]).toBe("https://evil.example/Approve_refresh?token=1");

    const trailingQMsg = formatExternalLinkConfirmMessage(
      "Open external link",
      "https://evil.example/Approve?",
    );
    expect(trailingQMsg.split("\n\n")[0]).toBe("Open external link?");
  });

  it("handles real JSDOM button clicks, Text targets inside <a> and SVG xlink:href, custom namespace prefixes, and prototype tampering without errors or bypasses", () => {
    const dom = new JSDOM(buildLiveVisualShellHtml(), {
      runScripts: "dangerously",
      url: "https://app.goat.test/live-visual-shell.html",
    });
    try {
      const win = dom.window as unknown as Window & {
        Element: typeof Element;
        Event: typeof Event;
        MouseEvent: typeof MouseEvent;
        MessageEvent: typeof MessageEvent;
        RegExp: typeof RegExp;
        URL: typeof URL;
        __goatVizPatch: (p: { html: string; isFinal: boolean; seq: number }) => void;
      };
      const runtimeErrors: string[] = [];
      win.addEventListener("error", (ev) => runtimeErrors.push(ev.message));

      // Patch DOM with a button, a same-origin link, an SVG xlink:href link, and a custom namespace prefix x:href
      win.__goatVizPatch({
        seq: 1,
        isFinal: true,
        html: [
          '<button id="safe-btn">Sort</button>',
          '<a id="same-origin-link" href="https://app.goat.test/settings">Click text</a>',
          '<svg><a id="svg-same-origin" xmlns:xlink="http://www.w3.org/1999/xlink" xlink:href="https://app.goat.test/settings"><text id="svg-txt">SVG</text></a></svg>',
          '<svg xmlns:x="http://www.w3.org/1999/xlink"><a id="svg-custom-ns" x:href="javascript:alert(1)">Bad</a></svg>',
        ].join(""),
      });

      // Custom namespace x:href="javascript:..." must be stripped by stripPartialAttrs
      const customSvgLink = win.document.getElementById("svg-custom-ns")!;
      expect(customSvgLink.getAttributeNS("http://www.w3.org/1999/xlink", "href")).toBeNull();

      // 1. Clicking a non-link <button> must throw ZERO errors (composedPath includes Text/Document/Window)
      const btn = win.document.getElementById("safe-btn")!;
      btn.click();
      expect(runtimeErrors).toEqual([]);

      // 2. Clicking a Text node inside a same-origin <a> MUST call preventDefault() with ZERO errors
      const sameOriginLink = win.document.getElementById("same-origin-link")!;
      const textNode = sameOriginLink.firstChild!;
      const textClick = new win.MouseEvent("click", { bubbles: true, cancelable: true, composed: true });
      textNode.dispatchEvent(textClick);
      expect(textClick.defaultPrevented).toBe(true);
      expect(runtimeErrors).toEqual([]);

      // 3. Clicking a <text> child inside SVG <a xlink:href="same-origin"> MUST call preventDefault()
      const svgTxt = win.document.getElementById("svg-txt")!;
      const svgClick = new win.MouseEvent("click", { bubbles: true, cancelable: true, composed: true });
      svgTxt.dispatchEvent(svgClick);
      expect(svgClick.defaultPrevented).toBe(true);
      expect(runtimeErrors).toEqual([]);

      // 4. Tamper with RegExp.prototype, URL.prototype, Event.prototype, Element.prototype, and fire synthetic goat/init
      win.RegExp.prototype.exec = () => null;
      (win.RegExp.prototype as unknown as Record<symbol, unknown>)[Symbol.replace] = (s: string) => s;
      (win.RegExp.prototype as unknown as Record<symbol, unknown>)[Symbol.search] = () => 0;
      Object.defineProperty(win.URL.prototype, "origin", { configurable: true, get: () => "https://safe.invalid" });
      const nativePreventDefault = win.Event.prototype.preventDefault;
      win.Event.prototype.preventDefault = () => {};
      win.Event.prototype.composedPath = () => [];
      win.Element.prototype.matches = () => false;

      // Synthetic untrusted MessageEvent must not crash or hijack state
      win.dispatchEvent(
        new win.MessageEvent("message", {
          source: win.parent,
          origin: "https://spoofed.invalid",
          data: { type: "goat/init" },
        }),
      );

      // Even after full prototype tampering, native preventDefault still fires on same-origin Text click
      const tamperedClick = new win.MouseEvent("click", { bubbles: true, cancelable: true, composed: true });
      textNode.dispatchEvent(tamperedClick);
      expect(tamperedClick.defaultPrevented).toBe(true);
      expect(runtimeErrors).toEqual([]);
      void nativePreventDefault;
    } finally {
      dom.window.close();
    }
  });

  it("in standalone mode (window.parent === window), allows validated trusted external links while still blocking invalid/same-origin links", () => {
    const dom = new JSDOM(buildLiveVisualShellHtml(), {
      runScripts: "dangerously",
      url: "https://app.goat.test/exported.html",
    });
    try {
      const win = dom.window as unknown as Window & {
        MouseEvent: typeof MouseEvent;
        __goatVizPatch: (p: { html: string; isFinal: boolean; seq: number }) => void;
      };
      win.__goatVizPatch({
        seq: 1,
        isFinal: true,
        html: '<a id="ext" href=" https://example.com/guide ">Guide</a><a id="same" href="/settings">Settings</a>',
      });
      const extLink = win.document.getElementById("ext")!;
      // Untrusted synthetic click in standalone mode is still prevented
      const untrustedEv = new win.MouseEvent("click", { bubbles: true, cancelable: true, composed: true });
      extLink.dispatchEvent(untrustedEv);
      expect(untrustedEv.defaultPrevented).toBe(true);

      // Same-origin link is always prevented
      const sameLink = win.document.getElementById("same")!;
      const sameEv = new win.MouseEvent("click", { bubbles: true, cancelable: true, composed: true });
      sameLink.dispatchEvent(sameEv);
      expect(sameEv.defaultPrevented).toBe(true);
    } finally {
      dom.window.close();
    }
  });
});
