// @vitest-environment jsdom
import type { EnvironmentId } from "@goat2/contracts";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../../../../host/client.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { getSharedWidgetViewportLru } from "../../goat2/timeline/widgetViewportLru.ts";
import { TimelineThreadContext } from "../../goat2/timeline/threadContext.ts";
import { HtmlRenderFrame } from "../../../components/chat/HtmlRenderFrame.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const docMounts = vi.hoisted(() => [] as string[]);

// The real document keeps the src it mounted with (BrowserDocumentFrame.tsx HtmlRenderDocument), and so does this one.
vi.mock("../../../components/files/BrowserDocumentFrame", async () => {
  const { createElement: h, useEffect, useState } = await import("react");
  return {
    HtmlRenderDocument: (props: { readonly src: string; readonly title: string }) => {
      const [src] = useState(props.src);
      useEffect(() => {
        docMounts.push(src);
      }, [src]);
      return h("iframe", { src, title: props.title, "data-testid": "html-render-doc" });
    },
  };
});

class NoopResizeObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
}

const HOUR_MS = 60 * 60_000;

function fakeHost(lifeMs: number) {
  let snapshot = { connection: "open" as "open" | "closed" | "connecting", disconnectCount: 0 };
  const listeners = new Set<() => void>();
  let minted = 0;
  const command = vi.fn(async (cmd: { readonly type: string }) => {
    if (cmd.type !== "create_asset_url") return { ok: false, error: "unexpected" };
    minted += 1;
    return {
      ok: true,
      value: { assetUrl: { relativeUrl: `/api/assets/tok-${minted}`, expiresAt: Date.now() + lifeMs } },
    };
  });
  const client = {
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    getSnapshot: () => snapshot,
    setDocumentHidden() {},
    command,
  } as unknown as HostClient;
  const setConnection = (connection: "open" | "closed" | "connecting") => {
    const disconnectCount = snapshot.connection === "open" && connection === "closed" ? snapshot.disconnectCount + 1 : snapshot.disconnectCount;
    snapshot = { ...snapshot, connection, disconnectCount };
    for (const listener of [...listeners]) listener();
  };
  return { client, command, setConnection };
}

const settle = () => act(async () => { await new Promise((resolve) => setTimeout(resolve, 10)); }); // discipline-allow: test-fixed-sleep moved unchanged (W7); flushes React effects and the widget hydration debounce in jsdom, no fake child or deadline

function docSrc(container: HTMLElement): string | null {
  return container.querySelector("[data-testid=html-render-doc]")?.getAttribute("src") ?? null;
}

/** Fills the shared viewport LRU (4 slots) with pinned widgets so the frame is evicted to its dehydrated placeholder. */
function evictFrame(): () => void {
  const lru = getSharedWidgetViewportLru();
  const releases = Array.from({ length: lru.maxActive }, (_, index) =>
    lru.register({ id: `pinned-test-${index}`, element: null, pinned: true, onActiveChange: () => {} }),
  );
  return () => {
    for (const release of releases) release();
  };
}

describe("HtmlRenderFrame asset URL lifetime", () => {
  let container: HTMLDivElement;
  let root: Root;
  let attachmentSeq = 0;

  beforeEach(() => {
    vi.stubGlobal("ResizeObserver", NoopResizeObserver);
    docMounts.length = 0;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  async function renderFrame(client: HostClient, title = "Chart", attachmentId?: string) {
    attachmentSeq += 1;
    const htmlRender = { attachmentId: attachmentId ?? `att-frame-${attachmentSeq}`, title };
    const render = (renderTitle: string) =>
      act(async () => {
        root.render(
          createElement(HostProvider, {
            value: { client, now: () => new Date(), desktop: false, build: null },
            children: createElement(
              TimelineThreadContext.Provider,
              { value: "thread-1" },
              createElement(HtmlRenderFrame, {
                environmentId: "env-1" as EnvironmentId,
                htmlRender: { ...htmlRender, title: renderTitle },
                threadRef: undefined,
              }),
            ),
          }),
        );
      });
    await render(title);
    await settle();
    return { rerender: render };
  }

  it("re-mints and swaps the page when the host connection drops and reopens", async () => {
    const host = fakeHost(HOUR_MS);
    await renderFrame(host.client);
    expect(docSrc(container)).toMatch(/\/api\/assets\/tok-1$/);

    await act(async () => host.setConnection("closed"));
    await settle();
    // The page already showing stays up while the host is away.
    expect(docSrc(container)).toMatch(/\/api\/assets\/tok-1$/);

    await act(async () => host.setConnection("open"));
    await settle();
    expect(host.command).toHaveBeenCalledTimes(2);
    expect(docSrc(container)).toMatch(/\/api\/assets\/tok-2$/);
  });

  it("keeps a showing page with a still-valid URL across re-renders and LRU reactivation", async () => {
    const host = fakeHost(HOUR_MS);
    const { rerender } = await renderFrame(host.client);
    expect(docSrc(container)).toMatch(/\/api\/assets\/tok-1$/);

    await rerender("Chart (renamed)");
    await settle();
    let release = () => {};
    await act(async () => {
      release = evictFrame();
    });
    await settle();
    expect(container.querySelector("[data-visual-dehydrated=true]")).not.toBeNull();
    await act(async () => release());
    await settle();

    expect(host.command).toHaveBeenCalledTimes(1);
    expect(docSrc(container)).toMatch(/\/api\/assets\/tok-1$/);
  });

  it("re-mints an expired URL before the page mounts again from the LRU placeholder", async () => {
    const host = fakeHost(10 * 60_000);
    await renderFrame(host.client);
    expect(docSrc(container)).toMatch(/\/api\/assets\/tok-1$/);

    let release = () => {};
    await act(async () => {
      release = evictFrame();
    });
    await settle();
    expect(docSrc(container)).toBeNull();

    const realNow = Date.now();
    vi.spyOn(Date, "now").mockReturnValue(realNow + 6 * 60_000);
    await act(async () => release());
    await settle();

    expect(host.command).toHaveBeenCalledTimes(2);
    expect(docSrc(container)).toMatch(/\/api\/assets\/tok-2$/);
    // The dead URL is never loaded again: the page mounts once with the new URL.
    expect(docMounts.map((src) => src.replace(/^.*\/api\/assets\//, ""))).toEqual(["tok-1", "tok-2"]);
  });

  it("re-mints a page that was dehydrated while the host connection dropped", async () => {
    const host = fakeHost(HOUR_MS);
    await renderFrame(host.client);
    let release = () => {};
    await act(async () => {
      release = evictFrame();
    });
    await settle();

    await act(async () => host.setConnection("closed"));
    await settle();
    expect(container.querySelector("[data-visual-dehydrated=true]")).not.toBeNull();
    await act(async () => host.setConnection("open"));
    await settle();
    await act(async () => release());
    await settle();

    expect(docSrc(container)).toMatch(/\/api\/assets\/tok-2$/);
    expect(docMounts.map((src) => src.replace(/^.*\/api\/assets\//, ""))).toEqual(["tok-1", "tok-2"]);
  });
});

describe("HtmlRenderFrame after a host restart nothing was mounted for", () => {
  it("re-mints on the next mount instead of reusing the cached URL from before the restart", async () => {
    vi.stubGlobal("ResizeObserver", NoopResizeObserver);
    const container = document.createElement("div");
    document.body.appendChild(container);
    const host = fakeHost(HOUR_MS);
    const mount = async () => {
      const root = createRoot(container);
      await act(async () => {
        root.render(
          createElement(HostProvider, {
            value: { client: host.client, now: () => new Date(), desktop: false, build: null },
            children: createElement(
              TimelineThreadContext.Provider,
              { value: "thread-1" },
              createElement(HtmlRenderFrame, {
                environmentId: "env-1" as EnvironmentId,
                htmlRender: { attachmentId: "att-unseen-restart", title: "Chart" },
                threadRef: undefined,
              }),
            ),
          }),
        );
      });
      await settle();
      return root;
    };
    try {
      const first = await mount();
      expect(docSrc(container)).toMatch(/\/api\/assets\/tok-1$/);
      await act(async () => first.unmount());

      // The host restarts while no asset URL user is mounted (the person is on another thread).
      host.setConnection("closed");
      host.setConnection("open");

      const second = await mount();
      expect(host.command).toHaveBeenCalledTimes(2);
      expect(docSrc(container)).toMatch(/\/api\/assets\/tok-2$/);
      await act(async () => second.unmount());
    } finally {
      container.remove();
      vi.unstubAllGlobals();
    }
  });
});
