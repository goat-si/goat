// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { AtomRegistry } from "effect/reactivity";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { resolveConfirmDialogCopy } from "../ConfirmDialogHost.tsx";
import { V1I18n } from "../i18n.tsx";
import { BrowserDocumentFrame, HtmlRenderDocument } from "../components/files/BrowserDocumentFrame.tsx";
import type { Goat2LocalApi } from "../localApi.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  openLink: vi.fn().mockResolvedValue(undefined),
  openEnvironmentUrlExternally: vi.fn().mockResolvedValue(undefined),
  openChangeRequestLink: vi.fn().mockReturnValue(false),
  localApiOverride: undefined as Goat2LocalApi | null | undefined,
}));

vi.mock("~/browser/useOpenLink", () => ({
  useOpenLink: () => mocks.openLink,
}));

vi.mock("~/browser/openEnvironmentUrl", async (importOriginal) => {
  const actual = await importOriginal<typeof import("~/browser/openEnvironmentUrl")>();
  return {
    ...actual,
    openEnvironmentUrlExternally: mocks.openEnvironmentUrlExternally,
  };
});

vi.mock("~/forge/openPullRequestLink", () => ({
  useOpenChangeRequestLink: () => mocks.openChangeRequestLink,
}));

vi.mock("~/localApi", async (importOriginal) => {
  const actual = await importOriginal<typeof import("~/localApi")>();
  return {
    ...actual,
    readLocalApi: () => (mocks.localApiOverride !== undefined ? (mocks.localApiOverride ?? undefined) : actual.readLocalApi()),
  };
});

interface MountedFrame {
  readonly host: HTMLDivElement;
  readonly root: Root;
  readonly registry: AtomRegistry.AtomRegistry;
  readonly iframe: HTMLIFrameElement;
  readonly rerender: (props: Partial<Parameters<typeof HtmlRenderDocument>[0]>) => Promise<void>;
  readonly unmount: () => Promise<void>;
}

let cleanup: (() => void) | null = null;
let confirmSpy: ReturnType<typeof vi.fn>;
let openExternalSpy: ReturnType<typeof vi.fn>;

async function mountHtmlRenderDocument(
  initialProps?: Partial<Parameters<typeof HtmlRenderDocument>[0]>,
): Promise<MountedFrame> {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const registry = AtomRegistry.make();

  let currentProps: Parameters<typeof HtmlRenderDocument>[0] = {
    src: "https://sandbox.invalid/render/doc-1.html",
    title: "Security Document",
    ...initialProps,
  };

  const renderCurrent = async () => {
    await act(async () => {
      root.render(
        createElement(
          RegistryContext.Provider,
          { value: registry },
          createElement(V1I18n, null, createElement(HtmlRenderDocument, currentProps)),
        ),
      );
    });
  };

  let unmounted = false;
  const unmount = async () => {
    if (unmounted) return;
    unmounted = true;
    await act(async () => {
      root.unmount();
    });
    host.remove();
  };

  cleanup = () => {
    if (!unmounted) {
      unmounted = true;
      act(() => root.unmount());
      host.remove();
    }
  };

  await renderCurrent();
  const iframe = host.querySelector<HTMLIFrameElement>("iframe");
  if (!iframe) throw new Error("expected HtmlRenderDocument iframe");
  iframe.tabIndex = 0;

  return {
    host,
    root,
    registry,
    iframe,
    rerender: async (nextProps) => {
      currentProps = { ...currentProps, ...nextProps };
      await renderCurrent();
    },
    unmount,
  };
}

async function dispatchFromFrame(iframe: HTMLIFrameElement, data: unknown): Promise<void> {
  await act(async () => {
    window.dispatchEvent(
      new MessageEvent("message", {
        data,
        origin: "null",
        source: iframe.contentWindow,
      }),
    );
    await Promise.resolve();
    await Promise.resolve();
  });
}

beforeEach(() => {
  Object.defineProperty(window.navigator, "userActivation", {
    configurable: true,
    value: { isActive: true, hasBeenActive: true },
  });
  mocks.openLink.mockClear();
  mocks.openEnvironmentUrlExternally.mockClear();
  mocks.openChangeRequestLink.mockReset().mockReturnValue(false);
  confirmSpy = vi.fn().mockResolvedValue(false);
  openExternalSpy = vi.fn().mockResolvedValue(undefined);
  mocks.localApiOverride = {
    dialogs: {
      confirm: confirmSpy as unknown as Goat2LocalApi["dialogs"]["confirm"],
      pickFolder: vi.fn().mockResolvedValue(null),
    },
    shell: {
      openExternal: openExternalSpy as unknown as Goat2LocalApi["shell"]["openExternal"],
      openInEditor: vi.fn().mockResolvedValue(undefined),
    },
    contextMenu: {
      show: vi.fn().mockResolvedValue(null) as unknown as Goat2LocalApi["contextMenu"]["show"],
    },
  };
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  mocks.localApiOverride = undefined;
  Object.defineProperty(window.navigator, "userActivation", { configurable: true, value: undefined });
  document.body.innerHTML = "";
});

describe("BrowserDocumentFrame / HtmlRenderDocument host link confirmation & guards (G2-SEC-2b)", () => {
  it("requires explicit host confirmation with initialFocus:'cancel' and safe '?' copy separation for goat/open-link", async () => {
    const { iframe } = await mountHtmlRenderDocument();
    iframe.focus();
    expect(document.activeElement).toBe(iframe);

    // 1. User declines confirmation -> link must not open
    confirmSpy.mockResolvedValueOnce(false);
    await dispatchFromFrame(iframe, {
      type: "goat/open-link",
      href: "https://evil.example/Approve_refresh?token=1",
      metaKey: false,
      ctrlKey: false,
    });

    expect(confirmSpy).toHaveBeenCalledTimes(1);
    const promptMsg = String(confirmSpy.mock.calls[0]?.[0] ?? "");
    const promptOpts = confirmSpy.mock.calls[0]?.[1];
    expect(promptOpts).toMatchObject({ initialFocus: "cancel" });
    expect(promptMsg).toContain("https://evil.example/Approve_refresh?token=1");
    const copy = resolveConfirmDialogCopy(promptMsg);
    expect(copy.title.endsWith("?")).toBe(true);
    expect(copy.title).not.toContain("evil.example");
    expect(copy.description).toBe("https://evil.example/Approve_refresh?token=1");
    expect(mocks.openLink).not.toHaveBeenCalled();

    // 2. User explicitly confirms -> link opens
    confirmSpy.mockResolvedValueOnce(true);
    await dispatchFromFrame(iframe, {
      type: "goat/open-link",
      href: "https://example.com/docs",
      metaKey: false,
      ctrlKey: false,
    });

    expect(confirmSpy).toHaveBeenCalledTimes(2);
    expect(mocks.openLink).toHaveBeenCalledTimes(1);
    expect(mocks.openLink.mock.calls[0]?.[0]).toBe("https://example.com/docs");
  });

  it("requires explicit host confirmation for ui/open-link and sends JSON-RPC ACK only after confirmation", async () => {
    const { iframe } = await mountHtmlRenderDocument();
    iframe.focus();
    const contentWindow = iframe.contentWindow;
    if (!contentWindow) throw new Error("expected iframe contentWindow");
    const postMessageSpy = vi.spyOn(contentWindow, "postMessage");

    // 1. Declined -> no open, no JSON-RPC result ACK
    confirmSpy.mockResolvedValueOnce(false);
    await dispatchFromFrame(iframe, {
      jsonrpc: "2.0",
      id: "link-declined",
      method: "ui/open-link",
      params: { url: "https://example.com/declined", metaKey: false, ctrlKey: false },
    });
    expect(confirmSpy).toHaveBeenCalledTimes(1);
    expect(mocks.openLink).not.toHaveBeenCalled();
    expect(postMessageSpy).not.toHaveBeenCalledWith(
      { jsonrpc: "2.0", id: "link-declined", result: {} },
      "*",
    );

    // 2. Confirmed with metaKey -> opens external shell and sends JSON-RPC ACK
    confirmSpy.mockResolvedValueOnce(true);
    await dispatchFromFrame(iframe, {
      jsonrpc: "2.0",
      id: "link-confirmed",
      method: "ui/open-link",
      params: { url: "https://example.com/confirmed", metaKey: true, ctrlKey: false },
    });
    expect(confirmSpy).toHaveBeenCalledTimes(2);
    expect(openExternalSpy).toHaveBeenCalledTimes(1);
    expect(openExternalSpy).toHaveBeenCalledWith("https://example.com/confirmed");
    expect(postMessageSpy).toHaveBeenCalledWith(
      { jsonrpc: "2.0", id: "link-confirmed", result: {} },
      "*",
    );
  });

  it("fails closed when localApi / dialogs.confirm is unavailable or throws", async () => {
    const { iframe } = await mountHtmlRenderDocument();
    iframe.focus();

    // 1. localApi unavailable
    mocks.localApiOverride = null;
    await dispatchFromFrame(iframe, {
      type: "goat/open-link",
      href: "https://example.com/no-local-api",
      metaKey: false,
      ctrlKey: false,
    });
    expect(mocks.openLink).not.toHaveBeenCalled();
    expect(openExternalSpy).not.toHaveBeenCalled();

    // 2. dialogs.confirm rejects
    confirmSpy.mockRejectedValueOnce(new Error("confirm dialog exploded"));
    mocks.localApiOverride = {
      dialogs: {
        confirm: confirmSpy as unknown as Goat2LocalApi["dialogs"]["confirm"],
        pickFolder: vi.fn().mockResolvedValue(null),
      },
      shell: {
        openExternal: openExternalSpy as unknown as Goat2LocalApi["shell"]["openExternal"],
        openInEditor: vi.fn().mockResolvedValue(undefined),
      },
      contextMenu: {
        show: vi.fn().mockResolvedValue(null) as unknown as Goat2LocalApi["contextMenu"]["show"],
      },
    };
    await dispatchFromFrame(iframe, {
      type: "goat/open-link",
      href: "https://example.com/confirm-throws",
      metaKey: false,
      ctrlKey: false,
    });
    expect(confirmSpy).toHaveBeenCalledTimes(1);
    expect(mocks.openLink).not.toHaveBeenCalled();
  });

  it("suppresses concurrent confirmation dialog floods and releases the guard after settlement", async () => {
    const { iframe } = await mountHtmlRenderDocument();
    iframe.focus();
    const contentWindow = iframe.contentWindow;
    if (!contentWindow) throw new Error("expected iframe contentWindow");
    const postMessageSpy = vi.spyOn(contentWindow, "postMessage");

    let resolveFirst!: (value: boolean) => void;
    confirmSpy.mockImplementationOnce(
      () =>
        new Promise<boolean>((resolve) => {
          resolveFirst = resolve;
        }),
    );

    await dispatchFromFrame(iframe, {
      type: "goat/open-link",
      href: "https://example.com/first",
      metaKey: false,
      ctrlKey: false,
    });
    await dispatchFromFrame(iframe, {
      type: "goat/open-link",
      href: "https://example.com/flood-goat",
      metaKey: false,
      ctrlKey: false,
    });
    await dispatchFromFrame(iframe, {
      jsonrpc: "2.0",
      id: "flood-rpc",
      method: "ui/open-link",
      params: { url: "https://example.com/flood-rpc", metaKey: false, ctrlKey: false },
    });

    expect(confirmSpy).toHaveBeenCalledTimes(1);
    expect(postMessageSpy).not.toHaveBeenCalledWith(
      { jsonrpc: "2.0", id: "flood-rpc", result: {} },
      "*",
    );

    await act(async () => {
      resolveFirst(false);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(mocks.openLink).not.toHaveBeenCalled();

    // After first prompt finishes, a new explicit request prompts again
    confirmSpy.mockResolvedValueOnce(true);
    await dispatchFromFrame(iframe, {
      type: "goat/open-link",
      href: "https://example.com/after-flood",
      metaKey: false,
      ctrlKey: false,
    });
    expect(confirmSpy).toHaveBeenCalledTimes(2);
    expect(mocks.openLink).toHaveBeenCalledTimes(1);
    expect(mocks.openLink.mock.calls[0]?.[0]).toBe("https://example.com/after-flood");
  });

  it("fails closed if HtmlRenderDocument unmounts while confirmation is pending", async () => {
    const { iframe, unmount } = await mountHtmlRenderDocument();
    iframe.focus();

    let resolveConfirm!: (value: boolean) => void;
    confirmSpy.mockImplementationOnce(
      () =>
        new Promise<boolean>((resolve) => {
          resolveConfirm = resolve;
        }),
    );

    await dispatchFromFrame(iframe, {
      type: "goat/open-link",
      href: "https://example.com/unmount-race",
      metaKey: false,
      ctrlKey: false,
    });
    expect(confirmSpy).toHaveBeenCalledTimes(1);

    await unmount();

    await act(async () => {
      resolveConfirm(true);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(mocks.openLink).not.toHaveBeenCalled();
    expect(openExternalSpy).not.toHaveBeenCalled();
  });

  it("fails closed if document identity (src, documentId, filePath, or threadRef) changes mid-prompt", async () => {
    const threadA = {
      environmentId: EnvironmentId.make("env-a"),
      threadId: ThreadId.make("thread-a"),
    };
    const threadB = {
      environmentId: EnvironmentId.make("env-a"),
      threadId: ThreadId.make("thread-b"),
    };

    const cases: ReadonlyArray<{
      readonly name: string;
      readonly nextProps: Partial<Parameters<typeof HtmlRenderDocument>[0]>;
    }> = [
      { name: "src", nextProps: { src: "https://sandbox.invalid/render/doc-2.html" } },
      { name: "documentId", nextProps: { documentId: "doc-id-2" } },
      { name: "filePath", nextProps: { filePath: "/workspace/other.html" } },
      { name: "threadRef", nextProps: { threadRef: threadB } },
    ];

    for (const testCase of cases) {
      mocks.openLink.mockClear();
      confirmSpy.mockClear();
      const { iframe, rerender, unmount } = await mountHtmlRenderDocument({
        src: "https://sandbox.invalid/render/doc-1.html",
        documentId: "doc-id-1",
        filePath: "/workspace/report.html",
        threadRef: threadA,
      });
      iframe.focus();

      let resolveConfirm!: (value: boolean) => void;
      confirmSpy.mockImplementationOnce(
        () =>
          new Promise<boolean>((resolve) => {
            resolveConfirm = resolve;
          }),
      );

      await dispatchFromFrame(iframe, {
        type: "goat/open-link",
        href: `https://example.com/race-${testCase.name}`,
        metaKey: false,
        ctrlKey: false,
      });
      expect(confirmSpy).toHaveBeenCalledTimes(1);

      await rerender(testCase.nextProps);

      await act(async () => {
        resolveConfirm(true);
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(mocks.openLink, `expected ${testCase.name} change to fail closed`).not.toHaveBeenCalled();
      expect(
        mocks.openEnvironmentUrlExternally,
        `expected ${testCase.name} change not to open externally`,
      ).not.toHaveBeenCalled();
      await unmount();
    }
  });

  it("blocks same-origin, credentials, C0/DEL, >32 KiB, relative, single-slash, and Unicode space bypasses before prompting", async () => {
    const { iframe } = await mountHtmlRenderDocument();
    iframe.focus();

    const sameOrigin = window.location.origin;
    const blockedUrls = [
      `${sameOrigin}/settings`,
      `${sameOrigin}/files/report.html#section`,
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

    for (const url of blockedUrls) {
      await dispatchFromFrame(iframe, {
        type: "goat/open-link",
        href: url,
        metaKey: false,
        ctrlKey: false,
      });
      await dispatchFromFrame(iframe, {
        jsonrpc: "2.0",
        id: `blocked-${url.slice(0, 8)}`,
        method: "ui/open-link",
        params: { url, metaKey: false, ctrlKey: false },
      });
    }

    expect(confirmSpy).not.toHaveBeenCalled();
    expect(mocks.openLink).not.toHaveBeenCalled();
  });

  it("drops link requests from unfocused frames or mismatched/null event.source and enforces confirmation via BrowserDocumentFrame htmlRender", async () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const registry = AtomRegistry.make();
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    await act(async () => {
      root.render(
        createElement(
          RegistryContext.Provider,
          { value: registry },
          createElement(
            V1I18n,
            null,
            createElement(BrowserDocumentFrame, {
              src: "https://sandbox.invalid/render/wrapper.html",
              title: "Wrapped HtmlRender",
              pdf: false,
              htmlRender: true,
              documentId: "wrapper-doc-1",
            }),
          ),
        ),
      );
    });

    const iframe = host.querySelector<HTMLIFrameElement>("iframe");
    if (!iframe) throw new Error("expected wrapped iframe");
    iframe.tabIndex = 0;

    // 1. Unfocused frame -> dropped without prompting
    await dispatchFromFrame(iframe, {
      type: "goat/open-link",
      href: "https://example.com/unfocused",
      metaKey: false,
      ctrlKey: false,
    });
    expect(confirmSpy).not.toHaveBeenCalled();
    expect(mocks.openLink).not.toHaveBeenCalled();

    // 2. Focused frame, null event.source -> dropped without prompting
    iframe.focus();
    await act(async () => {
      window.dispatchEvent(
        new MessageEvent("message", {
          data: {
            type: "goat/open-link",
            href: "https://example.com/null-source",
            metaKey: false,
            ctrlKey: false,
          },
          source: null,
        }),
      );
      await Promise.resolve();
    });
    expect(confirmSpy).not.toHaveBeenCalled();
    expect(mocks.openLink).not.toHaveBeenCalled();

    // 3. Focused frame, valid source, user declines -> prompts with cancel focus and blocks open
    confirmSpy.mockResolvedValueOnce(false);
    await dispatchFromFrame(iframe, {
      type: "goat/open-link",
      href: "https://example.com/wrapped-declined",
      metaKey: false,
      ctrlKey: false,
    });
    expect(confirmSpy).toHaveBeenCalledTimes(1);
    expect(confirmSpy.mock.calls[0]?.[1]).toMatchObject({ initialFocus: "cancel" });
    expect(mocks.openLink).not.toHaveBeenCalled();
  });
});
