// @vitest-environment jsdom
// W2-Pool multi-desktop Bot home: the Pool main row of a bot on another machine opens through the real BotChat, which
// subscribes to that machine's thread, shows its transcript and sends to it there.
import { act, createElement } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

// The list's own scroll calls, so a test can say nothing moved the chat.
const legend = vi.hoisted(() => ({
  scrollToEnd: vi.fn(),
  scrollToIndex: vi.fn(),
  scrollToOffset: vi.fn(),
}));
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
        scrollToEnd: legend.scrollToEnd,
        scrollToIndex: legend.scrollToIndex,
        scrollToOffset: legend.scrollToOffset,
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

import { ExpandedImageDialog } from "../deferredExpandedImageDialog.ts";
import { clearAssetUrlCache } from "../assets/assetUrls.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { BotChat } from "../app/BotChat.tsx";
import type { BotProfile, HostFrame } from "../host/wire.ts";
import { botRow, connectedClient, emitAssistant, installTimelineDomShims, makeBotCard, mountWithHost, type BotChatTestTransport } from "./botChatTestHarness.tsx";
import { poolMainReaderFor, poolMainRows } from "./poolMainBot.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const HOME = { nodeId: "m-home", name: "Home Mac" };
const THREAD = "thr-home-main";
let teardown: Array<() => void> = [];

afterEach(() => {
  for (const fn of teardown.reverse()) fn();
  teardown = [];
  document.body.innerHTML = "";
});

async function flush() {
  await act(async () => {
    // Microtasks only: the client's command promises and React's commit settle within a few turns.
    for (let i = 0; i < 10; i += 1) await Promise.resolve();
  });
}

function textbox(host: HTMLElement): HTMLElement {
  const el = host.querySelector<HTMLElement>('[data-goat2-composer] [role="textbox"]');
  if (!el) throw new Error("no composer textbox");
  return el;
}

async function typeAndSend(host: HTMLElement, text: string) {
  const box = textbox(host);
  const paste = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
  Object.defineProperty(paste, "clipboardData", {
    value: { getData: (type: string) => (type === "text/plain" ? text : ""), files: [], items: [], types: ["text/plain"] },
  });
  act(() => {
    box.dispatchEvent(new KeyboardEvent("keydown", { key: "v", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }));
    box.dispatchEvent(paste);
  });
  await act(async () => {
    box.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    await Promise.resolve();
  });
}

const subscribes = (transport: BotChatTestTransport) => transport.sent.filter((f) => f.type === "subscribe_thread");

describe("BotChat for the Hub on another machine", () => {
  it.each(["local", "second remote"])("keeps media on the Pool owner when a %s card shares its id", async (collision) => {
    await ExpandedImageDialog.preload();
    teardown.push(installTimelineDomShims(), clearAssetUrlCache);
    const other = { nodeId: "m-other", name: "Other" };
    const decoy = makeBotCard(THREAD, collision === "local" ? {} : { machine: other });
    const { transport, client } = connectedClient(decoy);
    teardown.push(() => client.close());
    const cards = transport.sent.find((f) => f.type === "subscribe_cards");
    const status = transport.sent.find((f) => f.type === "subscribe_host_status");
    if (!cards || !status) throw new Error("Missing host subscriptions");
    transport.emit({ type: "host_status", subId: status.subId, remoteAssets: true, remotePanels: true } as HostFrame);
    const card = makeBotCard(THREAD, { machine: HOME, cardSeq: 2 });
    transport.emit({ type: "card_changed", subId: cards.subId, card });
    transport.emit({ type: "cards_caught_up", subId: cards.subId, cursor: { epoch: "e1", cardSeq: 2 } });
    const mounted = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    teardown.push(mounted.unmount);
    await flush();
    expect(client.getSnapshot().state.cards[threadKey(THREAD, decoy.machine)]).toBeDefined();
    expect(client.getSnapshot().state.cards[threadKey(THREAD, HOME)]).toBeDefined();
    act(() => emitAssistant(transport, THREAD, 1, "image",
      "![inline](/tmp/shot.png)\n\n[home.png](file:///sibling/home.png)", "r-1", HOME));
    await flush();
    const link = mounted.host.querySelector<HTMLButtonElement>("button[data-markdown-file-link]");
    expect(link).not.toBeNull();
    act(() => link!.click());
    await flush();
    const requests = transport.sent.filter((f) => f.type === "workspace_asset_url");
    expect(requests).toMatchObject([
      { threadId: THREAD, machine: HOME, cwd: "/repo", relativePath: "/tmp/shot.png" },
      { threadId: THREAD, machine: HOME, cwd: "/repo", relativePath: "/sibling/home.png" },
    ]);
    act(() => {
      for (const request of requests) {
        transport.emit({
          type: "command_result", reqId: request.reqId, ok: true,
          value: { assetUrl: { relativeUrl: "/api/assets/pool" + request.relativePath, expiresAt: Date.now() + 300_000 } },
        } as HostFrame);
      }
    });
    await flush();
    expect(mounted.host.querySelector<HTMLImageElement>('img[alt="inline"]')?.src).toContain("/api/assets/pool/tmp/shot.png");
    expect(document.querySelector<HTMLImageElement>("[data-expanded-image-stage] img")?.src).toContain("/api/assets/pool/sibling/home.png");
  });

  it.each(["goat", "reviewer"])("reads and replies to %s through the live owner and roster", async (botId) => {
    teardown.push(installTimelineDomShims());
    const card = makeBotCard(THREAD, { botId, machine: HOME });
    const { transport, client } = connectedClient(card);
    const reader = poolMainReaderFor(client);
    teardown.push(reader.subscribe(() => {}));
    const sub = transport.sent.find((f) => f.type === "subscribe_host_status")!;
    const fence = { nodeId: HOME.nodeId, clusterId: "fleet", generation: "9007199254740993", rosterRevision: "2" };
    const poolOwner = { ...fence, v: 1, phase: "ready", roster: { "origin/goat": "goat", "origin/reviewer": "reviewer" } };
    transport.emit({ type: "host_status", subId: sub.subId, remoteBots: true, poolOwner, poolMain: { nodeId: HOME.nodeId, botId: "goat" } } as unknown as HostFrame);
    const request = transport.sent.find((f) => f.type === "list_bots")!;
    expect(request.machine?.nodeId).toBe(HOME.nodeId);
    const bots = ["goat", "reviewer"].map((id) => ({
      botId: id, name: id, purpose: "Check builds", face: { shape: "round", color: "zinc", goat: false },
      role: id === "goat" ? "main" : "member", sessionThreadId: id === botId ? THREAD : "other-session",
    } as BotProfile));
    transport.emit({ type: "command_result", reqId: request.reqId, ok: true, value: { bots } });
    await flush();
    const row = poolMainRows(client.getSnapshot().state.cards, reader.get()!).find((candidate) => candidate.botId === botId)!;
    const mounted = mountWithHost(client, createElement(BotChat, { bot: row, onOpenTask: vi.fn() }));
    teardown.push(mounted.unmount);
    await flush();

    expect(subscribes(transport)).toEqual([expect.objectContaining({ threadId: THREAD, machine: expect.objectContaining({ nodeId: HOME.nodeId }) })]);

    act(() => emitAssistant(transport, THREAD, 1, "msg-1", "Hello from the home Mac", "r-1", HOME));
    await flush();
    expect(mounted.host.textContent).toContain("Hello from the home Mac");

    const subId = subscribes(transport)[0]!.subId;
    act(() => transport.emit({ type: "text_append", subId, machine: HOME, threadId: THREAD, itemId: "step", streamKind: "assistant_text", offset: 0, text: "Checking the logs" }));
    await flush();
    const views = client.getSnapshot().state.threads;
    expect(views[threadKey(THREAD, HOME)]?.streaming.step).toBe("Checking the logs");
    expect(views[THREAD]).toBeUndefined();

    // The host opened the link to that machine (the composer holds a draft while it opens).
    const open = transport.sent.find((f) => f.type === "open_machine");
    if (open?.type !== "open_machine") throw new Error("no open_machine");
    expect(open.machine.nodeId).toBe(HOME.nodeId);
    act(() => transport.emit({ type: "command_result", reqId: open.reqId, ok: true, value: {} } as unknown as HostFrame));
    await flush();

    await typeAndSend(mounted.host, "Are you there?");
    await flush();
    const sends = transport.sent.filter((f) => f.type === "send_input");
    expect(sends).toEqual([expect.objectContaining({ threadId: THREAD, text: "Are you there?", expectedPoolOwner: fence, machine: expect.objectContaining({ nodeId: HOME.nodeId }) })]);
  });
});

it("refuses a stale BotChat reply even before React replaces the outgoing Hub", async () => {
  teardown.push(installTimelineDomShims());
  const card = makeBotCard(THREAD, { botId: "goat", machine: HOME });
  const { transport, client } = connectedClient(card);
  const reader = poolMainReaderFor(client);
  teardown.push(reader.subscribe(() => {}));
  const sub = transport.sent.find((f) => f.type === "subscribe_host_status")!;
  const publish = (nodeId: string) => transport.emit({ type: "host_status", subId: sub.subId, remoteBots: true, poolMain: { nodeId, botId: "goat" } } as unknown as HostFrame);
  publish(HOME.nodeId);
  const read = transport.sent.find((f) => f.type === "list_bots")!;
  const profile = { botId: "goat", name: "GOAT", role: "main", sessionThreadId: THREAD, purpose: "", face: { shape: "round", color: "zinc", goat: false } };
  transport.emit({ type: "command_result", reqId: read.reqId, ok: true, value: { bots: [profile] } } as unknown as HostFrame);
  await flush();
  const row = poolMainRows(client.getSnapshot().state.cards, reader.get()!)[0]!;
  const view = mountWithHost(client, createElement(BotChat, { bot: row, onOpenTask: vi.fn() }));
  teardown.push(view.unmount);
  await flush();
  const open = transport.sent.find((f) => f.type === "open_machine")!;
  act(() => {
    emitAssistant(transport, THREAD, 1, "answer", "Review complete", "run", HOME);
    transport.emit({ type: "command_result", reqId: open.reqId, ok: true, value: {} } as unknown as HostFrame);
  });
  await flush();
  expect(view.host.textContent).toContain("Review complete");
  act(() => publish("new-owner"));
  await typeAndSend(view.host, "Do not route this to either owner");
  expect(transport.sent.filter((f) => f.type === "send_input")).toEqual([]);
});
