// @vitest-environment jsdom
// Cmd+F / Ctrl+F in the GOAT Bot chat (owner 2026-12-10): the inline find bar opens on the bot's own conversation,
// the platform's own Find chord only, and never while a terminal, a dialog or a menu holds the keyboard. The find bar's
// Search history button is there too (ThreadFindHistory.test.tsx covers what it opens).
import { act, createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ListFooterComponent?: unknown;
    readonly className?: string;
    readonly ref?: { current: unknown } | ((value: unknown) => void);
  }) => {
    const { createElement: h, Fragment: F, useLayoutEffect } = require("react");
    useLayoutEffect(() => {
      const handle = {
        scrollToEnd: () => {},
        scrollToIndex: () => {},
        scrollToOffset: () => {},
        getScrollableNode: () => null,
        getState: () => ({ listen: () => () => {}, scroll: 0, scrollLength: 0, contentLength: 0, isAtEnd: true }),
      };
      if (typeof props.ref === "function") props.ref(handle);
      else if (props.ref) props.ref.current = handle;
    }, [props.ref]);
    return h(
      "div",
      { className: props.className, "data-mock-legend-list": "" },
      props.data.map((item, index) =>
        h(F, { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) }, props.renderItem({ item, index })),
      ),
      typeof props.ListFooterComponent === "function" ? h(props.ListFooterComponent) : (props.ListFooterComponent ?? null),
    );
  },
}));

import { BotChat } from "../app/BotChat.tsx";
import { closeThreadFindForSurface } from "../surfaces.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { botRow, connectedClient, emitAssistant, installTimelineDomShims, makeBotCard, mountWithHost } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD = "t-bot-find";
let teardown: Array<() => void> = [];

beforeEach(async () => {
  window.localStorage.clear();
  await loadWebLocale("ko");
  setWebLocaleForTest("en");
  closeThreadFindForSurface();
});

afterEach(() => {
  for (const fn of teardown.reverse()) fn();
  teardown = [];
  closeThreadFindForSurface();
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

async function flush() {
  await act(async () => {
    await Promise.resolve();
  });
}

async function openChat(platform: string) {
  vi.spyOn(window.navigator, "platform", "get").mockReturnValue(platform);
  teardown.push(installTimelineDomShims());
  const card = makeBotCard(THREAD);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(
    client,
    createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn(), onOpenWork: vi.fn() }),
  );
  teardown.push(mounted.unmount);
  act(() => emitAssistant(transport, THREAD, 1, "m-1", "The needle is in the deploy log, and a second needle in CI."));
  await flush();
  return mounted.host;
}

function press(target: Element, init: KeyboardEventInit): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { key: "f", code: "KeyF", bubbles: true, cancelable: true, ...init });
  act(() => {
    target.dispatchEvent(event);
  });
  return event;
}

function findInput(): HTMLInputElement | null {
  return document.querySelector<HTMLInputElement>('[data-thread-find-bar] input[type="search"]');
}

async function waitForFindInput(): Promise<HTMLInputElement> {
  for (let i = 0; i < 50; i += 1) {
    const input = findInput();
    if (input) return input;
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10));
    });
  }
  throw new Error("timed out waiting for lazy ThreadFindBar input");
}

describe("Cmd+F in the GOAT Bot chat", () => {
  it("opens the inline find bar on the bot conversation with Cmd+F on macOS, counts matches and closes on Escape", async () => {
    const host = await openChat("MacIntel");
    expect(findInput()).toBeNull();
    const event = press(host, { metaKey: true });
    expect(event.defaultPrevented).toBe(true);
    const input = await waitForFindInput();
    expect(document.activeElement).toBe(input);
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      setter.call(input, "needle");
      input!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await flush();
    expect(document.querySelector("[data-thread-find-bar]")?.textContent).toContain("1/2");
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    await flush();
    expect(findInput()).toBeNull();
  });

  it("uses Ctrl+F on Windows and Linux and leaves macOS Ctrl+F to text editing", async () => {
    const host = await openChat("MacIntel");
    const macCtrl = press(host, { ctrlKey: true });
    await flush();
    expect(macCtrl.defaultPrevented).toBe(false);
    expect(findInput()).toBeNull();
    vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
    press(host, { ctrlKey: true });
    expect(await waitForFindInput()).not.toBeNull();
  });

  it("leaves Cmd+F to a focused terminal and to an open dialog", async () => {
    const host = await openChat("MacIntel");
    const terminal = document.createElement("div");
    terminal.className = "xterm";
    const textarea = document.createElement("textarea");
    terminal.appendChild(textarea);
    document.body.appendChild(terminal);
    textarea.focus();
    const inTerminal = press(textarea, { metaKey: true });
    await flush();
    expect(inTerminal.defaultPrevented).toBe(false);
    expect(findInput()).toBeNull();
    terminal.remove();
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    document.body.appendChild(dialog);
    press(host, { metaKey: true });
    await flush();
    expect(findInput()).toBeNull();
    dialog.remove();
  });

  it("leaves Cmd+F to a file view's text field and to the right panel", async () => {
    await openChat("MacIntel");
    for (const attr of ["data-file-browser-panel", "data-preview-panel-mode"]) {
      const surface = document.createElement("div");
      surface.setAttribute(attr, "inline");
      const filter = document.createElement("input");
      surface.appendChild(filter);
      document.body.appendChild(surface);
      filter.focus();
      const event = press(filter, { metaKey: true });
      await flush();
      expect(event.defaultPrevented).toBe(false);
      expect(findInput()).toBeNull();
      surface.remove();
    }
  });

  it("offers Search history in the bot's find bar", async () => {
    const host = await openChat("MacIntel");
    press(host, { metaKey: true });
    await flush();
    expect(document.querySelector("[data-thread-find-history]")?.getAttribute("aria-label")).toBe("Search chat history");
  });
});
