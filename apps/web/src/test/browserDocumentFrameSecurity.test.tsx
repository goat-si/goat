// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { AtomRegistry } from "effect/reactivity";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { V1I18n } from "../i18n.tsx";
import { HtmlRenderDocument } from "../components/files/BrowserDocumentFrame.tsx";
import type { Goat2LocalApi } from "../localApi.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  openLink: vi.fn().mockResolvedValue(undefined),
  confirm: vi.fn().mockResolvedValue(true),
}));

vi.mock("~/browser/useOpenLink", () => ({
  useOpenLink: () => mocks.openLink,
}));

vi.mock("~/localApi", async (importOriginal) => {
  const actual = await importOriginal<typeof import("~/localApi")>();
  return {
    ...actual,
    readLocalApi: () =>
      ({
        dialogs: {
          confirm: mocks.confirm as unknown as Goat2LocalApi["dialogs"]["confirm"],
          pickFolder: vi.fn().mockResolvedValue(null),
        },
        shell: {
          openExternal: vi.fn().mockResolvedValue(undefined),
          openInEditor: vi.fn().mockResolvedValue(undefined),
        },
        contextMenu: {
          show: vi.fn().mockResolvedValue(null) as unknown as Goat2LocalApi["contextMenu"]["show"],
        },
      }) satisfies Goat2LocalApi,
  };
});

interface FakeChannelRecord {
  readonly posted: unknown[];
  handler: ((event: MessageEvent) => void) | null;
  closed: boolean;
}

const originalUserActivationDesc = Object.getOwnPropertyDescriptor(Navigator.prototype, "userActivation")
  ?? Object.getOwnPropertyDescriptor(window.navigator, "userActivation");

function setUserActivation(value: { isActive: boolean } | undefined) {
  Object.defineProperty(window.navigator, "userActivation", {
    configurable: true,
    value: value === undefined ? undefined : { isActive: value.isActive, hasBeenActive: value.isActive },
  });
}

function installFakeMessageChannel() {
  const channels: FakeChannelRecord[] = [];
  const original = globalThis.MessageChannel;
  class FakeMessageChannel {
    readonly record: FakeChannelRecord = { posted: [], handler: null, closed: false };
    port1 = {
      postMessage: (msg: unknown) => {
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

let cleanup: (() => void) | null = null;

beforeEach(() => {
  mocks.openLink.mockClear();
  mocks.confirm.mockReset().mockResolvedValue(true);
  setUserActivation({ isActive: true });
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  if (originalUserActivationDesc) {
    Object.defineProperty(window.navigator, "userActivation", originalUserActivationDesc);
  } else {
    Object.defineProperty(window.navigator, "userActivation", { configurable: true, value: undefined });
  }
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

async function mountDoc(onRuntimeError = vi.fn()) {
  const mc = installFakeMessageChannel();
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const registry = AtomRegistry.make();
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
    mc.restore();
  };
  await act(async () => {
    root.render(
      createElement(
        RegistryContext.Provider,
        { value: registry },
        createElement(
          V1I18n,
          null,
          createElement(HtmlRenderDocument, {
            src: "https://sandbox.invalid/doc.html",
            title: "Rendered Doc",
            onRuntimeError,
          }),
        ),
      ),
    );
  });
  const iframe = host.querySelector<HTMLIFrameElement>("iframe")!;
  iframe.tabIndex = 0;
  return { host, iframe, mc, onRuntimeError };
}

describe("P1-5: HtmlRenderDocument bridge revocation, origin==='null', strict userActivation, and MessageChannel", () => {
  it("rejects window messages whose origin is not 'null' and fails closed when userActivation is absent or false", async () => {
    const { iframe } = await mountDoc();
    iframe.focus();

    // Non-"null" origins must be rejected
    for (const origin of ["", "https://evil.example", window.location.origin]) {
      await act(async () => {
        window.dispatchEvent(
          new MessageEvent("message", {
            data: { type: "goat/open-link", href: "https://example.com/bad-origin", metaKey: false, ctrlKey: false },
            origin,
            source: iframe.contentWindow,
          }),
        );
        await Promise.resolve();
      });
    }
    expect(mocks.confirm).not.toHaveBeenCalled();

    // Missing or inactive userActivation must fail closed even with origin === "null"
    for (const uact of [undefined, { isActive: false }]) {
      setUserActivation(uact);
      await act(async () => {
        window.dispatchEvent(
          new MessageEvent("message", {
            data: { type: "goat/open-link", href: "https://example.com/no-activation", metaKey: false, ctrlKey: false },
            origin: "null",
            source: iframe.contentWindow,
          }),
        );
        await Promise.resolve();
      });
    }
    expect(mocks.confirm).not.toHaveBeenCalled();
  });

  it("transfers MessageChannel on load #1 with goatVizThemeMessage shape and revokes bridge completely on load > 1", async () => {
    const { host, iframe, mc, onRuntimeError } = await mountDoc();
    const postSpy = vi.spyOn(iframe.contentWindow!, "postMessage");

    // Load #1: single-shot goat/init with MessagePort transfer, theme in goatVizThemeMessage shape
    await act(async () => {
      iframe.dispatchEvent(new Event("load"));
    });
    expect(mc.channels).toHaveLength(1);
    const initCall = postSpy.mock.calls.find(
      ([msg]) => typeof msg === "object" && msg !== null && (msg as { type?: string }).type === "goat/init",
    );
    expect(initCall).toBeDefined();
    const initMsg = initCall![0] as { type: string; theme?: { type?: string; mode?: string; tokens?: unknown } };
    expect(initMsg.theme?.type).toBe("goat/theme");
    expect(initMsg.theme?.mode === "light" || initMsg.theme?.mode === "dark").toBe(true);
    expect(initMsg.theme?.tokens).toBeDefined();

    // Load #2 (unexpected navigation): closes port, unmounts iframe, reports error, drops future messages
    const callsBeforeSecondLoad = postSpy.mock.calls.length;
    await act(async () => {
      iframe.dispatchEvent(new Event("load"));
    });
    expect(mc.channels[0]!.closed).toBe(true);
    expect(host.querySelector("iframe")).toBeNull();
    expect(onRuntimeError).toHaveBeenCalledWith(
      expect.objectContaining({ kind: "runtime" }),
    );
    expect(postSpy.mock.calls.length).toBe(callsBeforeSecondLoad);

    // Messages arriving after revocation must be dropped
    await act(async () => {
      mc.channels[0]!.handler?.(
        new MessageEvent("message", {
          data: { type: "goat/open-link", href: "https://example.com/after-revoke", metaKey: false, ctrlKey: false },
        }),
      );
      await Promise.resolve();
    });
    expect(mocks.confirm).not.toHaveBeenCalled();
    expect(mocks.openLink).not.toHaveBeenCalled();
  });
});
