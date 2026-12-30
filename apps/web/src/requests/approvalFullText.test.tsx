// @vitest-environment jsdom
// The host cuts the summary of an engine's approval at 200 characters without a mark; the whole command is only in the
// request's item. In a thread, a bot chat and a worker panel a person must see the end of the command before Approve.
import { act, createElement, type ComponentProps, type ReactNode } from "react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { MachineRef } from "@goat2/contracts-rs";
import { BotChat } from "../app/BotChat.tsx";
import { type BotChatTestTransport, botRow, connectedClient, installTimelineDomShims, makeBotCard, mountWithHost } from "../bot-home/botChatTestHarness.tsx";
import { WorkerPanel } from "../bot-home/WorkerPanel.tsx";
import { composerDraftKeyForThread, setComposerDraftQuote } from "../composer/composerDraftStore.ts";
import { DOCK_PANELS } from "../dock/deferredDockPanels.tsx";
import { resetKeptRequestDocksForTests } from "../dock/keptDocks.ts";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { ClientFrame, RequestOpened, ThreadCard, TurnItem } from "../host/wire.ts";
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

const approvalItem = (prompt = COMMAND): TurnItem => ({
  ...makeItem(thread, "r1", "it-1", AT, { type: "approval_request", requestId: "codex:3:1", requestKind: "command", prompt, reason: "Writes outside the project", options: [{ decision: "decline", label: "No" }, { decision: "accept", label: "Yes, run it" }] }),
  status: "waiting",
});
type Feed = Awaited<ReturnType<typeof open>>;
type Approval = {
  withItem: boolean;
  request?: Partial<RequestOpened>;
  prompt?: string;
  beforeSettle?: (feed: Feed) => void;
};

function request(requestId: string, itemId: string | null, overrides: Partial<RequestOpened> = {}) {
  return { type: "request.opened", requestId, runId: "r1", itemId, kind: "approval", summary: SUMMARY, openedAt: AT, ...overrides } as const;
}

async function openApproval(place: Place, parts: Approval, machine?: MachineRef) {
  const feed = await open(place, machine);
  act(() => {
    feed.event(1, { type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null });
    if (parts.withItem) {
      feed.event(2, { type: "item.completed", runId: "r1", engineLocator: null, item: approvalItem(parts.prompt) });
    }
    feed.event(3, request("req-1", "it-1", parts.request));
    feed.caughtUp(3);
  });
  if (parts.beforeSettle) act(() => parts.beforeSettle?.(feed));
  await settle();
  return feed;
}

const card = (host: ParentNode) => host.querySelector<HTMLElement>('[data-chat-composer-top-drawer="true"]');
const button = (root: ParentNode | null, text: string) => [...(root?.querySelectorAll<HTMLButtonElement>("button") ?? [])].find((b) => b.textContent?.trim() === text) ?? null;
const sentOf = <T extends ClientFrame["type"]>(transport: BotChatTestTransport, type: T) => transport.sent.filter((f): f is Extract<ClientFrame, { type: T }> => f.type === type);
async function loadItem(feed: Feed) {
  act(() => button(card(feed.host), "Load the whole request")!.click());
  await settle();
  return sentOf(feed.transport, "get_turn_item")[0]!;
}

async function deliverItem(feed: Feed, { reqId }: { reqId: string }, turnItem: TurnItem) {
  act(() => feed.transport.emit({ type: "command_result", reqId, ok: true, value: { threadId: thread, turnItem } }));
  await settle();
}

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
    const feed = await openApproval(place, { withItem: true });
    expect(card(feed.host)?.querySelector('[data-approval-detail="complete"]')?.textContent).toBe(COMMAND);
    expect(button(card(feed.host), "Yes, run it")?.disabled).toBe(false);
    expect(card(feed.host)?.textContent).not.toContain(INCOMPLETE);
  });

  it("is shown to its end when it runs on another machine", async () => {
    const feed = await openApproval(place, { withItem: true }, STUDIO);
    expect(card(feed.host)?.querySelector('[data-approval-detail="complete"]')?.textContent).toBe(COMMAND);
  });

  it.each([["on this machine", undefined], ["on another machine", STUDIO]])("without its item says so, can be declined and loads the whole request (%s)", async (_where, machine) => {
    const feed = await openApproval(place, { withItem: false }, machine);
    const shown = () => card(feed.host);
    expect(shown()?.textContent).toContain(SUMMARY);
    expect(shown()?.textContent).toContain(INCOMPLETE);
    expect(button(shown(), "Approve")).toBeNull();
    expect(button(shown(), "Decline")?.disabled).toBe(false);

    const read = await loadItem(feed);
    expect(read).toMatchObject({ threadId: thread, itemId: "it-1", runId: "r1", ...(machine ? { machine: { nodeId: machine.nodeId } } : {}) });
    await deliverItem(feed, read, approvalItem());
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
    const feed = await openApproval("thread", { withItem: false });
    await deliverItem(feed, await loadItem(feed), turnItem);
    expect(card(feed.host)?.textContent).not.toContain("git push");
    expect(card(feed.host)?.textContent).toContain(INCOMPLETE);
    expect(card(feed.host)?.querySelector('[role="alert"]')?.textContent).toBe("Couldn't load this item.");
    expect(button(card(feed.host), "Load the whole request")?.disabled).toBe(false);
  });
});

describe("a request that cannot be loaded whole", () => {
  const PI = "{\"command\": \"" + "x".repeat(300) + "\n... 812 more characters not shown (sha256 " + "0a".repeat(32) + ")";
  const GAP = "echo start\n… [70000 bytes left out] …\necho end";
  const expectEnd = (feed: Feed, prompt: string) => {
    expect(card(feed.host)?.querySelector('[data-approval-detail="incomplete"]')?.textContent).toBe(prompt);
    expect(card(feed.host)?.textContent).toContain(INCOMPLETE);
    expect(button(card(feed.host), "Load the whole request")).toBeNull();
    expect(button(card(feed.host), "Yes, run it")).toBeNull();
    expect(button(card(feed.host), "Decline")?.disabled).toBe(false);
  };

  it("offers nothing to load when Pi cut it", async () => {
    const feed = await openApproval("thread", { withItem: true, prompt: PI });
    expectEnd(feed, PI);
  });

  it.each([["Pi cut it", false, PI], ["the host has no more of it", false, GAP], ["the host has no more than the log", true, GAP]])("shows what there is after loading, and does not offer it again: %s", async (_name, withItem, prompt) => {
    const feed = await openApproval("thread", { withItem, prompt });
    await deliverItem(feed, await loadItem(feed), approvalItem(prompt));
    expectEnd(feed, prompt);
    // Also after the card was folded and opened again.
    write(feed.host, "Use the staging folder");
    await settle();
    act(() => button(feed.host, "Review")!.click());
    await settle();
    expectEnd(feed, prompt);
  });
});

describe("an approval that never had an item", () => {
  it("cannot be approved when its text may be cut, and offers nothing to load", async () => {
    const feed = await openApproval("thread", { withItem: false, request: { itemId: null, origin: "agent" } });
    expect(card(feed.host)?.textContent).toContain(INCOMPLETE);
    expect(button(card(feed.host), "Approve")).toBeNull();
    expect(button(card(feed.host), "Load the whole request")).toBeNull();
    act(() => button(card(feed.host), "Decline")!.click());
    await settle();
    expect(sentOf(feed.transport, "resolve_request")).toEqual([expect.objectContaining({ requestId: "req-1", outcome: "decline" })]);
  });
});

describe("a typed yes", () => {
  const USE_BUTTON = "To approve this request, use the button on its card.";
  const alerts = (host: ParentNode) => [...host.querySelectorAll('[role="alert"]')].map((el) => el.textContent);
  const expectNothingSent = (feed: Feed) => {
    for (const type of ["send_chat_approval", "resolve_request", "send_input"] as const) expect(sentOf(feed.transport, type)).toEqual([]);
    expect(feed.host.querySelector('[role="textbox"]')?.textContent).toBe("yes");
  };

  async function typeYes(feed: Feed) {
    typeWord(feed.host, "yes");
    await settle();
  }

  async function sendChatAnswer(withItem: boolean, word: "yes" | "no") {
    const feed = await openApproval("thread", { withItem });
    typeWord(feed.host, word);
    await act(async () => {
      await vi.waitFor(() => expect(sentOf(feed.transport, "send_chat_approval")).toHaveLength(1), { timeout: 5000 });
    });
    return feed;
  }

  it("does not approve a command whose end is not shown, and stays in the message box", async () => {
    const feed = await openApproval("thread", { withItem: false });
    await typeYes(feed);
    expectNothingSent(feed);
  });

  // Only a thread on this machine takes a typed answer. Elsewhere the word used to decline and go to the agent.
  it.each([
    ["bot chat", undefined, false, INCOMPLETE], ["bot chat", undefined, true, USE_BUTTON],
    ["thread", STUDIO, false, INCOMPLETE], ["thread", STUDIO, true, USE_BUTTON],
  ] as const)("never declines in the %s, on %j, item loaded %s", async (place, machine, withItem, hint) => {
    const feed = await openApproval(place, { withItem }, machine);
    await typeYes(feed);
    expectNothingSent(feed);
    expect(alerts(feed.host)).toEqual([hint]);
    // It goes when the person writes on.
    typeWord(feed.host, ", but use the staging folder");
    await settle();
    expect(feed.host.querySelector('[role="alert"]')).toBeNull();
  });

  // With two open approvals a word answers neither, also in a thread on this machine.
  it("does not decline one of two approvals whose end is not shown", async () => {
    const feed = await openApproval("thread", { withItem: false, beforeSettle: (feed) =>
      feed.event(4, request("req-2", "it-2")),
    });
    await typeYes(feed);
    expectNothingSent(feed);
    expect(alerts(feed.host)).toEqual([INCOMPLETE]);
  });

  // Chat answers only one plain approval, with that word alone. Then the word used to decline what is on the screen.
  it("does not decline in a thread on this machine when a word cannot answer it", async () => {
    const two = await openApproval("thread", { withItem: true, beforeSettle: (two) =>
      two.event(4, request("req-2", null, { summary: "Ship it?" })),
    });
    await typeYes(two);
    expectNothingSent(two);
    expect(alerts(two.host)).toEqual([USE_BUTTON]);
    cleanup?.();

    const quote = await openApproval("thread", { withItem: true, beforeSettle: () =>
      setComposerDraftQuote(composerDraftKeyForThread(thread), { excerpt: "Fixed the login.", messageId: "m-1" }),
    });
    await typeYes(quote);
    expectNothingSent(quote);
    expect(alerts(quote.host)).toEqual([USE_BUTTON]);
  });

  it("does not decline when the host does not take the word as an answer", async () => {
    const feed = await sendChatAnswer(true, "yes");
    act(() => feed.transport.emit({ type: "command_result", reqId: sentOf(feed.transport, "send_chat_approval")[0]!.reqId, ok: false, error: { code: "invalid_request", reason: "invalid_params", message: "no", retryable: false } } as never));
    await settle();
    expect(sentOf(feed.transport, "resolve_request")).toEqual([]);
    expect(sentOf(feed.transport, "send_input")).toEqual([]);
    expect(alerts(feed.host)).toEqual([USE_BUTTON]);
  });

  it("loses its hint when the person writes on, and when the whole request is there", async () => {
    const feed = await openApproval("thread", { withItem: false });
    await typeYes(feed);
    expect(alerts(feed.host)).toEqual([INCOMPLETE]);
    write(feed.host, ", but use the staging folder");
    await settle();
    expect(alerts(feed.host)).toEqual([]);
    cleanup?.();

    const loaded = await openApproval("thread", { withItem: false });
    await typeYes(loaded);
    expect(alerts(loaded.host)).toEqual([INCOMPLETE]);
    act(() => loaded.event(4, { type: "item.completed", runId: "r1", engineLocator: null, item: approvalItem() } as never));
    await settle();
    expect(alerts(loaded.host)).toEqual([]);
  });

  it.each([["thread", undefined], ["bot chat", undefined], ["thread", STUDIO]] as const)("keeps its hint on its own request (%s, %j)", async (place, machine) => {
    const feed = await openApproval(place, { withItem: false }, machine);
    await typeYes(feed);
    expect(alerts(feed.host)).toEqual([INCOMPLETE]);
    // It is answered on another device, and the next one is there.
    act(() => {
      feed.event(4, { type: "request.resolved", requestId: "req-1", outcome: "accept" } as never);
      feed.event(5, request("req-2", "it-2"));
    });
    await settle();
    expect(alerts(feed.host)).toEqual([]);
  });

  it("loses its hint when the person looks at another request, and when none is left", async () => {
    const two = await openApproval("thread", { withItem: false, beforeSettle: (two) =>
      two.event(4, request("req-2", "it-2")),
    });
    await typeYes(two);
    expect(alerts(two.host)).toEqual([INCOMPLETE]);
    act(() => button(two.host, "Review")!.click());
    await settle();
    expect(alerts(two.host)).toEqual([INCOMPLETE]);
    act(() => two.host.querySelector<HTMLButtonElement>("[data-dock-pager-next]")!.click());
    await settle();
    expect(alerts(two.host)).toEqual([]);
    cleanup?.();

    const last = await openApproval("thread", { withItem: true, beforeSettle: () =>
      setComposerDraftQuote(composerDraftKeyForThread(thread), { excerpt: "Fixed the login.", messageId: "m-1" }),
    });
    await typeYes(last);
    expect(alerts(last.host)).toEqual([USE_BUTTON]);
    act(() => last.event(4, { type: "request.resolved", requestId: "req-1", outcome: "accept" } as never));
    await settle();
    expect(alerts(last.host)).toEqual([]);
  });

  it("other words still decline and go to the agent, as the message box says", async () => {
    const feed = await openApproval("bot chat", { withItem: false });
    expect(feed.host.innerHTML).toContain("Send a message to decline and redirect the agent");
    typeWord(feed.host, "Use the staging folder");
    await settle();
    expect(sentOf(feed.transport, "resolve_request")).toEqual([expect.objectContaining({ requestId: "req-1", outcome: "decline" })]);
  });

  // Typing folds the card and hides the placeholder that says what a message does.
  it.each(["thread", "bot chat"] as const)("while the person types, the folded card says that the message declines (%s)", async (place) => {
    const note = "Send a message to decline and redirect the agent";
    const cap = (host: ParentNode) => host.querySelector("[data-dock-deferred-cap]")?.textContent;
    const cut = await openApproval(place, { withItem: false });
    write(cut.host, "Use the staging folder");
    await settle();
    expect(cap(cut.host)).toBe("Approval waiting" + note + "Review");
    cleanup?.();
    // A whole approval keeps its quiet line.
    const whole = await openApproval(place, { withItem: true });
    write(whole.host, "Use the staging folder");
    await settle();
    expect(cap(whole.host)).toBe("Approval waitingReview");
  });

  it("approves the same command once it is shown whole", async () => {
    await sendChatAnswer(true, "yes");
  });

  it("a typed no still declines the command whose end is not shown", async () => {
    await sendChatAnswer(false, "no");
  });
});
