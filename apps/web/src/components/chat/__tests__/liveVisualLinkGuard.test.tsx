// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { __resetWidgetViewportLruForTests } from "../../../timeline/widgetViewportLru.ts";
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
});
