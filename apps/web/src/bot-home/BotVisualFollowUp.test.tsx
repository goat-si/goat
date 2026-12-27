// @vitest-environment jsdom
// A live-html visual in a bot reply can ask a follow-up (goat-viz `followUp(prompt)`): the bot chat sends that prompt
// to the bot as the person's next message, as the mobile bot chat does (GoatBotScreen.tsx onVisualFollowUp).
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
    const { createElement: h, Fragment, useLayoutEffect } = require("react");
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
        h(Fragment, { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) }, props.renderItem({ item, index })),
      ),
      typeof props.ListFooterComponent === "function" ? h(props.ListFooterComponent) : (props.ListFooterComponent ?? null),
    );
  },
}));

import { BotChat } from "../app/BotChat.tsx";
import {
  completeConfirmDialogClose,
  readConfirmDialogState,
  resetConfirmDialogForTests,
  respondToConfirmDialog,
  subscribeConfirmDialogHost,
} from "../confirmDialog.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { botRow, connectedClient, emitAssistant, installTimelineDomShims, makeBotCard, mountWithHost, threadSubId } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD = "t-bot-viz-follow-up";

interface FakePort {
  handler: ((event: MessageEvent) => void) | null;
}

let teardown: Array<() => void> = [];

function installFakeMessageChannel() {
  const ports: FakePort[] = [];
  const original = globalThis.MessageChannel;
  class FakeMessageChannel {
    readonly record: FakePort = { handler: null };
    port1 = {
      postMessage: () => {},
      addEventListener: (type: string, fn: (ev: MessageEvent) => void) => {
        if (type === "message") this.record.handler = fn;
      },
      removeEventListener: () => {},
      start: () => {},
      close: () => {},
    };
    port2 = {};
    constructor() {
      ports.push(this.record);
    }
  }
  vi.stubGlobal("MessageChannel", FakeMessageChannel);
  teardown.push(() => vi.stubGlobal("MessageChannel", original));
  return ports;
}

beforeEach(() => {
  window.localStorage.clear();
  setWebLocaleForTest("en");
  resetConfirmDialogForTests();
  Object.defineProperty(window.navigator, "userActivation", {
    configurable: true,
    value: { isActive: true, hasBeenActive: true },
  });
  teardown.push(
    subscribeConfirmDialogHost(() => {
      const state = readConfirmDialogState();
      if (state.status === "confirming") {
        respondToConfirmDialog(true);
        completeConfirmDialogClose();
      }
    }),
  );
  teardown.push(installTimelineDomShims());
  const origGA = Element.prototype.getAnimations;
  Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: () => [] });
  teardown.push(() => Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: origGA }));
});

afterEach(() => {
  for (const fn of teardown.reverse()) fn();
  teardown = [];
  resetConfirmDialogForTests();
  Object.defineProperty(window.navigator, "userActivation", { configurable: true, value: undefined });
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
}

async function openVisual(cardPatch: Parameters<typeof makeBotCard>[1] = {}) {
  const ports = installFakeMessageChannel();
  const card = makeBotCard(THREAD, cardPatch);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
  teardown.push(mounted.unmount);
  const reply = ["Here is the trend:", "", "```live-html", '<div class="viz-card">chart</div>', "```"].join("\n");
  act(() => emitAssistant(transport, THREAD, 1, "msg-viz", reply));
  await act(async () => {
    // ChatMarkdown imports LiveVisualFrame on the first live-html fence.
    await vi.dynamicImportSettled();
  });
  const frame = mounted.host.querySelector<HTMLIFrameElement>('[data-message-id="msg-viz"] iframe');
  expect(frame).not.toBeNull();
  await act(async () => {
    frame!.dispatchEvent(new Event("load"));
  });
  const port = ports.at(-1);
  expect(port?.handler).toBeTypeOf("function");
  frame!.tabIndex = 0;
  frame!.focus();
  const followUp = async (prompt: string) => {
    await act(async () => {
      port!.handler!(new MessageEvent("message", { data: { type: "goat/follow-up", prompt, title: "Trend" } }));
    });
    await flush();
  };
  const sentTexts = () =>
    transport.sent.flatMap((frame) => (frame.type === "send_input" && "text" in frame ? [String((frame as { text: unknown }).text)] : []));
  const emit = (bodies: ReadonlyArray<Record<string, unknown>>) =>
    act(() => {
      bodies.forEach((body, i) => {
        const seq = 2 + i;
        transport.emit({ type: "thread_event", subId: threadSubId(transport), threadId: THREAD, line: { v: 1, seq, at: new Date(Date.UTC(2026, 10, 30, 0, 0, seq)).toISOString(), ...body } as never });
      });
      transport.emit({ type: "thread_caught_up", subId: threadSubId(transport), threadId: THREAD, cursor: { epoch: "e1", seq: 1 + bodies.length } });
    });
  return { followUp, sentTexts, emit, host: mounted.host };
}

describe("bot chat live-html follow-up", () => {
  it("sends a visual's follow-up prompt to the bot as the next message", async () => {
    const { followUp, sentTexts } = await openVisual();
    await followUp("Show March in detail");
    expect(sentTexts()).toContain("Show March in detail");
  });

  it("sends nothing for a blank prompt", async () => {
    const { followUp, sentTexts } = await openVisual();
    await followUp("   ");
    expect(sentTexts()).toEqual([]);
  });

  it("sends nothing while the host has stopped writing this thread (fenced)", async () => {
    const { followUp, sentTexts } = await openVisual({ fenced: true } as never);
    await followUp("Show March in detail");
    expect(sentTexts()).toEqual([]);
  });

  it("puts the prompt in the composer while an approval waits in the dock, never past it", async () => {
    const { followUp, sentTexts, emit, host } = await openVisual();
    emit([
      { type: "run.started", runId: "r-2", inputIds: [], generation: 2, engineRef: null },
      { type: "request.opened", requestId: "rq-1", runId: "r-2", itemId: null, kind: "approval", summary: "Approve deploy?", context: null, options: null, recommended: null, item: null, origin: null, expiresAt: null, secret: null, handoff: null },
    ]);
    await flush();
    await followUp("Show March in detail");
    expect(sentTexts()).toEqual([]);
    expect(host.querySelector('[data-testid="composer-editor"]')?.textContent).toContain("Show March in detail");
  });
});

