// @vitest-environment jsdom
// The host cuts the summary of an engine's approval at 200 characters without a mark; the whole command is only in the
// request's item. In a thread, a bot chat and a worker panel a person must see the end of the command before Approve.
import { act, createElement, type ComponentProps, type ReactNode } from "react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { MachineRef } from "@goat2/contracts-rs";
import { BotChat } from "../app/BotChat.tsx";
import { type BotChatTestTransport, botRow, connectedClient, installTimelineDomShims, makeBotCard, mountWithHost } from "../bot-home/botChatTestHarness.tsx";
import { WorkerPanel } from "../bot-home/WorkerPanel.tsx";
import { DOCK_PANELS } from "../dock/deferredDockPanels.tsx";
import { resetKeptRequestDocksForTests } from "../dock/keptDocks.ts";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { ClientFrame, ThreadCard } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { loadDeferredSurfaces } from "../surfaces.ts";
import { ThreadMode } from "../threads/ThreadMode.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
vi.setConfig({ testTimeout: 30_000 });

const AT = "2026-11-30T00:00:10Z";
const END = "rm -rf /tmp/release";
const COMMAND = "cd /srv/app && " + Array.from({ length: 12 }, (_, i) => `cp build/part-${i}.tar dist/part-${i}.tar`).join(" && ") + " && " + END;
const SUMMARY = COMMAND.slice(0, 200);
const INCOMPLETE = "This text may be incomplete. You can approve it once the whole request is shown.";
const STUDIO: MachineRef = { nodeId: "peer-1", name: "Mac Studio" };

beforeAll(loadDeferredSurfaces);
beforeAll(async () => { await Promise.all(DOCK_PANELS.map((part) => part.preload())); });

let restore: () => void;
let cleanup: (() => void) | null = null;
beforeEach(() => {
  vi.useFakeTimers();
  window.localStorage.clear();
  restore = installTimelineDomShims();
  resetKeptRequestDocksForTests();
  setWebLocaleForTest("en");
});
afterEach(() => {
  cleanup?.();
  cleanup = null;
  restore();
  setWebLocaleForTest(null);
  vi.useRealTimers();
  document.body.innerHTML = "";
});

const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(60); });

const UI = { mode: "threads", threadId: null, botId: "main", panelThreadId: null, nativeAgent: null, sidebarOpen: false, threadsFoldOpen: false, snoozedShelfOpen: false, readPositions: {}, firstSeenAnswers: {}, hostReadState: false };
type Place = "thread" | "bot chat" | "worker panel";
const PLACES: ReadonlyArray<Place> = ["thread", "bot chat", "worker panel"];

function node(place: Place, card: ThreadCard, key: string): ReactNode {
  if (place === "bot chat") return <BotChat bot={{ ...botRow(card), botId: "bot-" + card.id }} onOpenTask={vi.fn()} />;
  if (place === "worker panel") return <WorkerPanel threadId={key} onBack={vi.fn()} onOpen={vi.fn()} />;
  return createElement(ThreadMode, { ui: { ...UI, threadId: key }, setUi: vi.fn(), rail: null, lights: null, stamp: null, toggleSidebar: vi.fn() } as unknown as ComponentProps<typeof ThreadMode>);
}

/** A thread and a bot of its own for every case: the message box keeps what was typed for each. */
let thread = "t0";
let count = 0;
async function open(place: Place, machine?: MachineRef) {
  thread = `t${++count}`;
  const card = makeBotCard(thread, {
    status: "needs_you", openAsks: 1, needsYou: { kind: "approval", summary: SUMMARY }, activeRunId: "r1",
    ...(place === "bot chat" ? {} : place === "thread" ? { kind: "user", botId: null } : { kind: "worker", parent: { threadId: "t-main", byItemId: "i" } }),
    ...(machine ? { machine } : {}),
  } as Partial<ThreadCard>);
  const { client, transport } = connectedClient(card);
  const mounted = mountWithHost(client, node(place, card, machine ? threadKey(thread, machine) : thread));
  cleanup = () => { mounted.unmount(); client.close(); };
  act(() => {
    for (const status of transport.sent.filter((f) => f.type === "subscribe_host_status")) transport.emit({ type: "host_status", subId: (status as { subId: string }).subId, remoteThreadCommands: true } as never);
  });
  await settle();
  const sub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread" && f.threadId === thread);
  if (!sub) throw new Error("no thread subscription");
  const at = { subId: sub.subId, threadId: thread, ...(machine ? { machine } : {}) };
  const event = (seq: number, ev: Parameters<typeof makeLine>[2]) => transport.emit({ type: "thread_event", ...at, line: makeLine(seq, AT, ev) });
  const caughtUp = (seq: number) => transport.emit({ type: "thread_caught_up", ...at, cursor: { epoch: "e1", seq } });
  return { host: mounted.host, client, transport, event, caughtUp };
}

const approvalItem = (prompt = COMMAND) => ({
  ...makeItem(thread, "r1", "it-1", AT, { type: "approval_request", requestId: "codex:3:1", requestKind: "command", prompt, reason: "Writes outside the project", options: [{ decision: "decline", label: "No" }, { decision: "accept", label: "Yes, run it" }] } as never),
  status: "waiting",
});
const ask = (feed: Awaited<ReturnType<typeof open>>, parts: { readonly withItem: boolean; readonly request?: object }) => act(() => {
  feed.event(1, { type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null });
  if (parts.withItem) feed.event(2, { type: "item.completed", runId: "r1", engineLocator: null, item: approvalItem() } as never);
  feed.event(3, { type: "request.opened", requestId: "req-1", runId: "r1", itemId: "it-1", kind: "approval", summary: SUMMARY, openedAt: AT, ...parts.request } as never);
  feed.caughtUp(3);
});

const card = (host: ParentNode) => host.querySelector<HTMLElement>('[data-chat-composer-top-drawer="true"]');
const button = (root: ParentNode | null, text: string) => [...(root?.querySelectorAll<HTMLButtonElement>("button") ?? [])].find((b) => b.textContent?.trim() === text) ?? null;
const sentOf = <T extends ClientFrame["type"]>(transport: BotChatTestTransport, type: T) => transport.sent.filter((f): f is Extract<ClientFrame, { type: T }> => f.type === type);
function write(host: HTMLElement, text: string) {
  const box = host.querySelector<HTMLElement>('[role="textbox"]')!;
  const paste = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
  Object.defineProperty(paste, "clipboardData", { value: { getData: (type: string) => (type === "text/plain" ? text : ""), files: [], items: [], types: ["text/plain"] } });
  act(() => { box.dispatchEvent(paste); });
  return box;
}
function typeWord(host: HTMLElement, text: string) {
  const box = write(host, text);
  act(() => { box.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })); });
}

describe.each(PLACES)("a long command in the %s", (place) => {
  it("is shown to its end beside Approve", async () => {
    const feed = await open(place);
    ask(feed, { withItem: true });
    await settle();
    expect(card(feed.host)?.querySelector('[data-approval-detail="complete"]')?.textContent).toBe(COMMAND);
    expect(button(card(feed.host), "Yes, run it")?.disabled).toBe(false);
    expect(card(feed.host)?.textContent).not.toContain(INCOMPLETE);
  });

  it("is shown to its end when it runs on another machine", async () => {
    const feed = await open(place, STUDIO);
    ask(feed, { withItem: true });
    await settle();
    expect(card(feed.host)?.querySelector('[data-approval-detail="complete"]')?.textContent).toBe(COMMAND);
  });

  it.each([["on this machine", undefined], ["on another machine", STUDIO]])("without its item says so, can be declined and loads the whole request (%s)", async (_where, machine) => {
    const feed = await open(place, machine);
    ask(feed, { withItem: false });
    await settle();
    const shown = () => card(feed.host);
    expect(shown()?.textContent).toContain(SUMMARY);
    expect(shown()?.textContent).toContain(INCOMPLETE);
    expect(button(shown(), "Approve")).toBeNull();
    expect(button(shown(), "Decline")?.disabled).toBe(false);

    act(() => button(shown(), "Load the whole request")!.click());
    await settle();
    const [read] = sentOf(feed.transport, "get_turn_item");
    expect(read).toMatchObject({ threadId: thread, itemId: "it-1", runId: "r1", ...(machine ? { machine: { nodeId: machine.nodeId } } : {}) });
    act(() => feed.transport.emit({ type: "command_result", reqId: read!.reqId, ok: true, value: { threadId: thread, turnItem: approvalItem() } } as never));
    await settle();
    expect(shown()?.querySelector('[data-approval-detail="complete"]')?.textContent).toBe(COMMAND);
    expect(shown()?.textContent).not.toContain(INCOMPLETE);
    act(() => button(shown(), "Yes, run it")!.click());
    await settle();
    expect(sentOf(feed.transport, "resolve_request")).toEqual([expect.objectContaining({ requestId: "req-1", outcome: "accept" })]);
  });
});

describe("the whole request that is loaded", () => {
  it.each([
    ["another item", { ...approvalItem("git push --force"), id: "it-9" }],
    ["the item of another turn", { ...approvalItem("git push --force"), runId: "r0" }],
    ["an item that is no approval", { ...makeItem(thread, "r1", "it-1", AT, { type: "assistant_message", messageId: "m", text: "git push --force", streaming: false }) }],
  ])("is never %s", async (_name, turnItem) => {
    const feed = await open("thread");
    ask(feed, { withItem: false });
    await settle();
    act(() => button(card(feed.host), "Load the whole request")!.click());
    await settle();
    act(() => feed.transport.emit({ type: "command_result", reqId: sentOf(feed.transport, "get_turn_item")[0]!.reqId, ok: true, value: { threadId: thread, turnItem } } as never));
    await settle();
    expect(card(feed.host)?.textContent).not.toContain("git push");
    expect(card(feed.host)?.textContent).toContain(INCOMPLETE);
    expect(card(feed.host)?.querySelector('[role="alert"]')?.textContent).toBe("Couldn't load this item.");
    expect(button(card(feed.host), "Load the whole request")?.disabled).toBe(false);
  });
});

describe("an approval that never had an item", () => {
  it("cannot be approved when its text may be cut, and offers nothing to load", async () => {
    const feed = await open("thread");
    ask(feed, { withItem: false, request: { itemId: null, origin: "agent" } });
    await settle();
    expect(card(feed.host)?.textContent).toContain(INCOMPLETE);
    expect(button(card(feed.host), "Approve")).toBeNull();
    expect(button(card(feed.host), "Load the whole request")).toBeNull();
    act(() => button(card(feed.host), "Decline")!.click());
    await settle();
    expect(sentOf(feed.transport, "resolve_request")).toEqual([expect.objectContaining({ requestId: "req-1", outcome: "decline" })]);
  });
});

describe("a typed yes", () => {
  it("does not approve a command whose end is not shown, and stays in the message box", async () => {
    const feed = await open("thread");
    ask(feed, { withItem: false });
    await settle();
    typeWord(feed.host, "yes");
    await settle();
    expect(sentOf(feed.transport, "send_chat_approval")).toEqual([]);
    expect(sentOf(feed.transport, "resolve_request")).toEqual([]);
    expect(sentOf(feed.transport, "send_input")).toEqual([]);
    expect(feed.host.querySelector('[role="textbox"]')?.textContent).toBe("yes");
  });

  // Only a thread on this machine takes a typed answer. Elsewhere the word used to decline and go to the agent.
  it.each([
    ["bot chat", undefined, false, INCOMPLETE], ["bot chat", undefined, true, "To approve this request, use the button on its card."],
    ["thread", STUDIO, false, INCOMPLETE], ["thread", STUDIO, true, "To approve this request, use the button on its card."],
  ] as const)("never declines in the %s, on %j, item loaded %s", async (place, machine, withItem, hint) => {
    const feed = await open(place, machine);
    ask(feed, { withItem });
    await settle();
    typeWord(feed.host, "yes");
    await settle();
    for (const type of ["send_chat_approval", "resolve_request", "send_input"] as const) expect(sentOf(feed.transport, type)).toEqual([]);
    expect(feed.host.querySelector('[role="textbox"]')?.textContent).toBe("yes");
    expect([...feed.host.querySelectorAll('[role="alert"]')].map((el) => el.textContent)).toEqual([hint]);
    // It goes when the person writes on.
    typeWord(feed.host, ", but use the staging folder");
    await settle();
    expect(feed.host.querySelector('[role="alert"]')).toBeNull();
  });

  // With two open approvals a word answers neither, also in a thread on this machine.
  it("does not decline one of two approvals whose end is not shown", async () => {
    const feed = await open("thread");
    ask(feed, { withItem: false });
    act(() => feed.event(4, { type: "request.opened", requestId: "req-2", runId: "r1", itemId: "it-2", kind: "approval", summary: SUMMARY, openedAt: AT } as never));
    await settle();
    typeWord(feed.host, "yes");
    await settle();
    for (const type of ["send_chat_approval", "resolve_request", "send_input"] as const) expect(sentOf(feed.transport, type)).toEqual([]);
    expect(feed.host.querySelector('[role="textbox"]')?.textContent).toBe("yes");
    expect([...feed.host.querySelectorAll('[role="alert"]')].map((el) => el.textContent)).toEqual([INCOMPLETE]);
  });

  it("other words still decline and go to the agent, as the message box says", async () => {
    const feed = await open("bot chat");
    ask(feed, { withItem: false });
    await settle();
    expect(feed.host.innerHTML).toContain("Send a message to decline and redirect the agent");
    typeWord(feed.host, "Use the staging folder");
    await settle();
    expect(sentOf(feed.transport, "resolve_request")).toEqual([expect.objectContaining({ requestId: "req-1", outcome: "decline" })]);
  });

  // Typing folds the card and hides the placeholder that says what a message does.
  it.each(["thread", "bot chat"] as const)("while the person types, the folded card says that the message declines (%s)", async (place) => {
    const note = "Send a message to decline and redirect the agent";
    const cap = (host: ParentNode) => host.querySelector("[data-dock-deferred-cap]")?.textContent;
    const cut = await open(place);
    ask(cut, { withItem: false });
    await settle();
    write(cut.host, "Use the staging folder");
    await settle();
    expect(cap(cut.host)).toBe("Approval waiting" + note + "Review");
    cleanup?.();
    // A whole approval keeps its quiet line.
    const whole = await open(place);
    ask(whole, { withItem: true });
    await settle();
    write(whole.host, "Use the staging folder");
    await settle();
    expect(cap(whole.host)).toBe("Approval waitingReview");
  });

  it("approves the same command once it is shown whole", async () => {
    const feed = await open("thread");
    ask(feed, { withItem: true });
    await settle();
    typeWord(feed.host, "yes");
    await act(async () => { await vi.waitFor(() => expect(sentOf(feed.transport, "send_chat_approval")).toHaveLength(1), { timeout: 5000 }); });
  });

  it("a typed no still declines the command whose end is not shown", async () => {
    const feed = await open("thread");
    ask(feed, { withItem: false });
    await settle();
    typeWord(feed.host, "no");
    await act(async () => { await vi.waitFor(() => expect(sentOf(feed.transport, "send_chat_approval")).toHaveLength(1), { timeout: 5000 }); });
  });
});
