// @vitest-environment jsdom
import { act, createElement, useRef } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { RailMorePopover } from "../surfaces.ts";
import { isImeComposingEvent } from "./ime.ts";
import { NARROW_VIEWPORT_QUERY, useResponsiveSidebar } from "./useNarrowViewport.ts";
import { SettingsNav } from "../settings/SettingsNav.tsx";
import { NewBotDialog } from "../bot-home/NewBot.tsx";
import { HostProvider } from "../host/HostProvider.tsx";
import { ProvidersProvider } from "../providers/context.tsx";
import type { HostClient } from "../host/client.ts";
import type { HostProviderPort } from "../providers/hostProviderPort.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProviderDetail } from "../providers/ProviderDetail.tsx";
import type { ServerProviderEntry } from "../providers/wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
const origMatchMedia = window.matchMedia;

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function keyDownEvent(
  key: string,
  options: { isComposing?: boolean; keyCode?: number; bubbles?: boolean; cancelable?: boolean } = {},
): KeyboardEvent {
  const event = new KeyboardEvent("keydown", {
    key,
    isComposing: options.isComposing ?? false,
    bubbles: options.bubbles ?? true,
    cancelable: options.cancelable ?? true,
  });
  if (options.keyCode !== undefined) {
    Object.defineProperty(event, "keyCode", { value: options.keyCode, configurable: true });
  }
  return event;
}

function setInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

beforeEach(() => {
  document.body.innerHTML = "";
  window.matchMedia = vi.fn((query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
    dispatchEvent: vi.fn(() => true),
  })) as unknown as typeof window.matchMedia;
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  window.matchMedia = origMatchMedia;
  vi.restoreAllMocks();
});

describe("isImeComposingEvent", () => {
  it("detects active IME composition across native, React nativeEvent, and macOS keyCode 229", () => {
    expect(isImeComposingEvent({ isComposing: true, keyCode: 13 })).toBe(true);
    expect(isImeComposingEvent({ isComposing: false, keyCode: 229 })).toBe(true);
    expect(isImeComposingEvent({ nativeEvent: { isComposing: true, keyCode: 27 } })).toBe(true);
    expect(isImeComposingEvent({ nativeEvent: { isComposing: false, keyCode: 229 } })).toBe(true);
    expect(isImeComposingEvent({ isComposing: false, keyCode: 13 })).toBe(false);
    expect(isImeComposingEvent({ nativeEvent: { isComposing: false, keyCode: 27 }, keyCode: 27 })).toBe(false);
    expect(isImeComposingEvent({})).toBe(false);
  });
});

describe("W7-3b IME guards in apps/web/src", () => {
  it("useResponsiveSidebar ignores Escape during IME composition (isComposing and keyCode 229)", () => {
    window.matchMedia = vi.fn((query: string) => ({
      matches: query === NARROW_VIEWPORT_QUERY,
      media: query,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(() => true),
    })) as unknown as typeof window.matchMedia;

    let state: ReturnType<typeof useResponsiveSidebar> | null = null;
    function Harness() {
      state = useResponsiveSidebar(true, () => {});
      return createElement("div", { "data-open": String(state.overlayOpen) });
    }

    render(createElement(Harness));
    act(() => state!.openOverlay());
    expect(state!.overlayOpen).toBe(true);

    act(() => {
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: true, keyCode: 27 }));
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 229 }));
    });
    expect(state!.overlayOpen).toBe(true);

    act(() => {
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 27 }));
    });
    expect(state!.overlayOpen).toBe(false);
  });

  it("SettingsNav ignores Enter/Escape in search input and '/' shortcut during IME composition", () => {
    const onOpen = vi.fn();
    const host = render(createElement(SettingsNav, { path: "/settings/general", onOpen }));
    const search = host.querySelector<HTMLInputElement>('input[aria-label="Search settings"]')!;
    expect(search).not.toBeNull();

    // Window "/" shortcut ignored while composing or keyCode 229.
    expect(document.activeElement).not.toBe(search);
    act(() => {
      document.body.dispatchEvent(keyDownEvent("/", { isComposing: true, keyCode: 191 }));
      document.body.dispatchEvent(keyDownEvent("/", { isComposing: false, keyCode: 229 }));
    });
    expect(document.activeElement).not.toBe(search);

    // Normal "/" focuses search.
    act(() => {
      document.body.dispatchEvent(keyDownEvent("/", { isComposing: false, keyCode: 191 }));
    });
    expect(document.activeElement).toBe(search);

    act(() => {
      setInputValue(search, "gen");
    });
    expect(search.value).toBe("gen");

    // Enter during IME composition must not navigate away.
    act(() => {
      search.dispatchEvent(keyDownEvent("Enter", { isComposing: true, keyCode: 13 }));
      search.dispatchEvent(keyDownEvent("Enter", { isComposing: false, keyCode: 229 }));
    });
    expect(onOpen).not.toHaveBeenCalled();

    // Escape during IME composition must not clear query or blur.
    act(() => {
      search.dispatchEvent(keyDownEvent("Escape", { isComposing: true, keyCode: 27 }));
      search.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 229 }));
    });
    expect(search.value).toBe("gen");
    expect(document.activeElement).toBe(search);

    // Normal Enter navigates to first matched section; normal Escape clears and blurs.
    act(() => {
      search.dispatchEvent(keyDownEvent("Enter", { isComposing: false, keyCode: 13 }));
    });
    expect(onOpen).toHaveBeenCalledTimes(1);

    act(() => {
      search.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 27 }));
    });
    expect(search.value).toBe("");
    expect(document.activeElement).not.toBe(search);
  });

  it("NewBotDialog ignores Escape during IME composition (isComposing and keyCode 229)", () => {
    const onClose = vi.fn();
    const fakeClient = {
      command: vi.fn(),
      watchSettings: () => () => {},
      watchFleet: () => () => {},
      getSnapshot: () => ({ state: { cards: {} }, connection: "open" }),
      subscribe: () => () => {},
      setDocumentHidden: () => {},
    } as unknown as HostClient;
    const fakePort = {
      subscribe: () => () => {},
      onRefused: () => () => {},
      watchState: () => () => {},
      call: vi.fn(),
    } as unknown as HostProviderPort;

    const host = render(
      <HostProvider value={{ client: fakeClient, now: () => new Date(), desktop: false, build: null }}>
        <ProvidersProvider port={fakePort}>
          <NewBotDialog onClose={onClose} onCreated={vi.fn()} />
        </ProvidersProvider>
      </HostProvider>,
    );
    const nameInput = host.querySelector<HTMLInputElement>('input[aria-label="Name"]')!;
    expect(nameInput).not.toBeNull();
    nameInput.focus();

    act(() => {
      nameInput.dispatchEvent(keyDownEvent("Escape", { isComposing: true, keyCode: 27 }));
      nameInput.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 229 }));
    });
    expect(onClose).not.toHaveBeenCalled();

    act(() => {
      nameInput.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 27 }));
    });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("RailMorePopover ignores Escape during IME composition while searching bots", async () => {
    const onClose = vi.fn();
    function Harness() {
      const anchorRef = useRef<HTMLDivElement>(null);
      return createElement(
        "div",
        null,
        createElement("div", { ref: anchorRef }),
        createElement(RailMorePopover, {
          anchorRef,
          bots: [{ botId: "b1", name: "Helper", line: "Assists", role: "member", face: null }],
          railBots: [],
          destinations: [],
          isCustomized: false,
          onPinBot: vi.fn(),
          onUnpinBot: vi.fn(),
          onToggleDestination: vi.fn(),
          onMoveDestination: vi.fn(),
          onResetDestinations: vi.fn(),
          onClose,
        }),
      );
    }

    render(createElement(Harness));
    await act(async () => { await vi.dynamicImportSettled(); });
    const search = document.body.querySelector<HTMLInputElement>('input[aria-label="Search bots"]')!;
    expect(search).not.toBeNull();
    search.focus();

    act(() => {
      search.dispatchEvent(keyDownEvent("Escape", { isComposing: true, keyCode: 27 }));
      search.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 229 }));
    });
    expect(onClose).not.toHaveBeenCalled();

    act(() => {
      search.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 27 }));
    });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("ProviderDetail sign-in terminal input ignores Enter during IME composition", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const fakePort = {
      subscribe: () => () => {},
      onRefused: () => () => {},
      watchState: () => () => {},
      call: call as unknown as HostProviderPort["call"],
    } as unknown as HostProviderPort;
    const base = demoProviderEntries("2026-11-30T11:55:00.000Z")[0]!;
    const entry = {
      ...base,
      authFlow: {
        phase: "waiting",
        flowId: "flow-ime",
        interaction: { type: "terminal", id: "step-term", output: "Enter token:" },
      },
    } as unknown as ServerProviderEntry;

    const host = render(
      <ProvidersProvider port={fakePort}>
        <ProviderDetail
          entry={entry}
          now={Date.parse("2026-11-30T12:00:00.000Z")}
          onKeptOff={() => {}}
          onRemoved={() => {}}
          onSelect={() => {}}
        />
      </ProvidersProvider>,
    );
    const input = host.querySelector<HTMLInputElement>('input[aria-label="Type into the sign-in terminal"]')!;
    expect(input).not.toBeNull();

    act(() => {
      setInputValue(input, "secret");
    });

    act(() => {
      input.dispatchEvent(keyDownEvent("Enter", { isComposing: true, keyCode: 13 }));
      input.dispatchEvent(keyDownEvent("Enter", { isComposing: false, keyCode: 229 }));
    });
    expect(call).not.toHaveBeenCalled();

    await act(async () => {
      input.dispatchEvent(keyDownEvent("Enter", { isComposing: false, keyCode: 13 }));
      await Promise.resolve();
    });
    expect(call).toHaveBeenCalledWith(
      "providerAuth.respond",
      expect.objectContaining({
        instanceId: entry.instanceId,
        flowId: "flow-ime",
        interactionId: "step-term",
        response: { type: "terminal", data: "secret\r" },
      }),
    );
  });
});
