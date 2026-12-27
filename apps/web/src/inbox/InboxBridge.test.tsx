// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { blankCard } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { OutboxEntry } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { setGoat2InboxSource } from "../surfaces.shell.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { loadDeferredSurfaces } from "../surfaces.ts";
import { InboxScreen } from "./InboxScreen.tsx";
import { currentGoat2InboxPort } from "./source.ts";
import { InboxBridge, isRemoteCard, waitsOnLocalPerson, waitsOnPerson } from "./InboxBridge.tsx";

type PublishedSource = Parameters<typeof setGoat2InboxSource>[0];
const published = vi.hoisted(() => ({ last: null as unknown }));
vi.mock("../surfaces.shell.ts", async (importOriginal) => {
  const real = await importOriginal<typeof import("../surfaces.shell.ts")>();
  return {
    ...real,
    setGoat2InboxSource: (source: PublishedSource) => {
      published.last = source;
      real.setGoat2InboxSource(source);
    },
  };
});

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) { this.sent.push(f); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => this.frames.delete(cb); }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => this.states.delete(cb); }
  close() { this.state = "closed"; }
  open() { this.state = "open"; for (const cb of this.states) cb("open"); }
  emit(f: HostFrame) { for (const cb of this.frames) cb(f); }
}

const memoryStorage = () => {
  let entries: OutboxEntry[] = [];
  return { load: () => entries, save: (next: OutboxEntry[]) => { entries = next; } };
};

const makeCard = (id: string, cardSeq: number, patch: Partial<ThreadCard> = {}): ThreadCard => ({
  ...blankCard(id, "thread", id, `2026-12-01T00:00:${String(cardSeq % 60).padStart(2, "0")}Z`, {
    botId: null,
    parent: null,
    model: "m",
    cwd: "/tmp",
  }),
  cardSeq,
  ...patch,
});

/** The host refuses subscribe_inbox (an older host): the bridge falls back to bounded per-thread watches. */
const refuseInbox = (transport: ScriptedTransport) => {
  const sub = [...transport.sent].reverse().find((f): f is Extract<ClientFrame, { type: "subscribe_inbox" }> => f.type === "subscribe_inbox");
  act(() => transport.emit({ type: "error", subId: sub?.subId ?? "", code: "not_available", message: "older host" }));
};
const threadSubscriptions = (transport: ScriptedTransport) => transport.sent.filter((f) => f.type === "subscribe_thread");

afterEach(() => {
  setGoat2InboxSource(null);
  document.body.innerHTML = "";
  vi.useRealTimers();
});

describe("InboxBridge on the host's subscribe_inbox stream", () => {
  it("watches no thread: card rows before the first snapshot, host rows after it (remote included), across a reconnect", () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const cardsSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards")!;
    const peerA = { nodeId: "peer-a", name: "Peer A" };
    const peerB = { nodeId: "peer-b", name: "Peer B" };
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: makeCard("local", 1, { status: "needs_you", openAsks: 1 }) });
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: makeCard("listed", 2, { status: "needs_you", openAsks: 1, machine: peerA }) });
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: makeCard("unlisted", 3, { status: "needs_you", openAsks: 1, machine: peerB }) });
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e", cardSeq: 3 } });
    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(InboxBridge) })));
    const keys = { local: threadKey("local"), listed: threadKey("listed", peerA), unlisted: threadKey("unlisted", peerB) };
    const source = () => published.last as NonNullable<PublishedSource>;

    // Before the host's first snapshot every waiting thread is a card row, none is watched.
    expect(threadSubscriptions(transport)).toEqual([]);
    expect(source().waiting).toEqual([]);
    expect([...(source().unwatched ?? [])].sort()).toEqual([keys.local, keys.listed, keys.unlisted].sort());

    const item = (threadId: string, machine?: typeof peerA) => ({
      id: "pending:" + threadId + ":req",
      source: "pending_request" as const,
      kind: "approval" as const,
      counted: true,
      ...(machine ? { machine } : { dock: { threadId, requestId: "req" } }),
      from: { threadId, threadTitle: threadId },
      title: "Approve " + threadId,
      context: "",
      options: [],
      recommended: null,
      expiresAt: null,
      status: "open" as const,
      answer: null,
      answeredBy: null,
      createdAt: "2026-12-06T01:00:00Z",
      updatedAt: "2026-12-06T01:00:00Z",
      humanRequired: true,
      routedTo: "person" as const,
    });
    const snapshot = () => {
      const sub = [...transport.sent].reverse().find((f): f is Extract<ClientFrame, { type: "subscribe_inbox" }> => f.type === "subscribe_inbox")!;
      act(() => transport.emit({ type: "inbox", subId: sub.subId, items: [item("local"), item("listed", peerA)] }));
      return sub.subId;
    };
    snapshot();
    // The host lists the local ask and peer A's ask; peer B's waiting thread (not listed yet) stays a card row.
    expect(threadSubscriptions(transport)).toEqual([]);
    expect(source().inbox?.items.map((i) => i.from.threadId)).toEqual(["local", "listed"]);
    expect(source().waiting).toEqual([]);
    expect(source().unwatched).toEqual([keys.unlisted]);

    // A reconnect subscribes again and still watches nothing.
    act(() => {
      transport.state = "closed";
      for (const cb of (transport as unknown as { states: Set<(s: ConnectionState) => void> }).states) cb("closed");
      transport.open();
    });
    // Neither the socket nor the card snapshot authorizes yesterday's private requests.
    expect(source().inbox).toBeNull();
    expect([...(source().unwatched ?? [])].sort()).toEqual([keys.local, keys.listed, keys.unlisted].sort());
    const resubscribed = snapshot();
    expect(threadSubscriptions(transport)).toEqual([]);
    expect(source().unwatched).toEqual([keys.unlisted]);

    act(() => root.unmount());
    expect(transport.sent).toContainEqual({ type: "unsubscribe", subId: resubscribed });
    expect(published.last).toBeNull();
    client.close();
  });
});

describe("before the host has said what waits on the person", () => {
  beforeAll(loadDeferredSurfaces);
  const open = () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const view = createElement("div", null, createElement(InboxBridge), createElement(InboxScreen, { onOpenThread: vi.fn(), onOpenComputerUseSettings: vi.fn() }));
    act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: view })));
    const subId = (type: ClientFrame["type"]) => (transport.sent.findLast((f) => f.type === type) as { subId: string }).subId;
    return { transport, host, subId, close: () => { act(() => root.unmount()); client.close(); } };
  };
  const expectLoading = (host: HTMLElement) => {
    expect(host.querySelector("[data-inbox-loading]")).not.toBeNull();
    expect(host.querySelector("[data-inbox-detail-loading]")).not.toBeNull();
    expect(host.querySelector("[data-inbox-empty]")).toBeNull();
  };

  it("shows the list loading, and says all caught up only once the stream answered", () => {
    const { transport, host, subId, close } = open();
    expectLoading(host);
    act(() => transport.emit({ type: "inbox", subId: subId("subscribe_inbox"), items: [] }));
    expect(host.querySelector("[data-inbox-loading]")).toBeNull();
    expect(host.querySelector("[data-inbox-empty]")).not.toBeNull();
    close();
  });

  it("says the connection is lost instead of that nothing waits", () => {
    const { transport, host, subId, close } = open();
    act(() => transport.emit({ type: "inbox", subId: subId("subscribe_inbox"), items: [] }));
    const waiting = () => host.querySelector("[data-inbox-waiting-count]")?.textContent;
    expect(waiting()).toBe("Waiting (0)");
    act(() => {
      transport.state = "closed";
      for (const cb of (transport as unknown as { states: Set<(s: ConnectionState) => void> }).states) cb("closed");
    });
    expect(waiting()).toBe("Waiting");
    expect(host.querySelector("[data-inbox-sidebar-offline]")?.textContent).toContain("Not connected to the host");
    expect(host.textContent).not.toContain("Nothing waiting on you");
    close();
  });

  it("on a host without the stream, waits for the cards", async () => {
    const { transport, host, subId, close } = open();
    refuseInbox(transport);
    expectLoading(host);
    act(() => transport.emit({ type: "cards_caught_up", subId: subId("subscribe_cards"), cursor: { epoch: "e", cardSeq: 0 } }));
    await act(async () => { await vi.waitFor(() => expect(published.last).toMatchObject({ loading: false })); });
    expect(host.querySelector("[data-inbox-empty]")).not.toBeNull();
    close();
  });
});

describe("another machine's asks, answered from the Inbox", () => {
  beforeAll(loadDeferredSurfaces);
  const machine = { nodeId: "peer-a", name: "Peer A" };
  const at = "2026-12-06T01:00:00Z";
  const summary = "The engine could not start. Retry or drop?";

  /** The Inbox over the host's stream with one ask of Peer A: a summary that names no request (ws/feeds_inbox.rs). */
  function mountRemoteAsk(kind: string) {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const sent = <T extends ClientFrame["type"]>(type: T) => transport.sent.filter((f): f is Extract<ClientFrame, { type: T }> => f.type === type);
    const cardsSub = sent("subscribe_cards")[0]!;
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: makeCard("far", 1, { status: "needs_you", openAsks: 1, needsYou: { kind, summary } as ThreadCard["needsYou"], machine }) });
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e", cardSeq: 1 } });
    for (const sub of sent("subscribe_host_status")) transport.emit({ type: "host_status", subId: sub.subId, remoteThreadCommands: true, remoteSecretAnswers: true } as unknown as HostFrame);
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date("2026-12-06T01:15:00Z"), desktop: false, build: null },
      children: [createElement(InboxBridge, { key: "bridge" }), createElement(InboxScreen, { key: "screen", onOpenThread: () => {} })] })));
    const list = (title: string) => act(() => transport.emit({ type: "inbox", subId: sent("subscribe_inbox").at(-1)!.subId, items: [{
      // A decision is listed as a durable one, any other ask as a pending request (ws/feeds_inbox.rs).
      id: (kind === "decision" ? "decision" : "pending") + ":far:remote-peer-a-" + kind, machine, source: kind === "decision" ? "decision" : "pending_request", kind, counted: true, dock: null, from: { threadId: "far", threadTitle: "Far" },
      title, context: "", options: [], recommended: null, expiresAt: null, status: "open", answer: null, answeredBy: null,
      createdAt: at, updatedAt: at, humanRequired: false, routedTo: "person", truncated: true,
    }] } as unknown as HostFrame));
    list(summary);
    let seq = 0;
    type FarView = ReturnType<HostClient["getSnapshot"]>["state"]["threads"][string];
    /** Resolves when the client tells its subscribers (once per animation frame) that Peer A's thread got there. */
    const farThread = (reached: (view: FarView | undefined) => boolean) => new Promise<void>((resolve) => {
      const stop = client.subscribe(() => {
        if (!reached(client.getSnapshot().state.threads[threadKey("far", machine)])) return;
        stop();
        resolve();
      });
    });
    const emitLines = async (...lines: Record<string, unknown>[]) => {
      const sub = sent("subscribe_thread").findLast((f) => f.machine?.nodeId === machine.nodeId);
      if (!sub) throw new Error("the selected ask's thread is not read from its machine");
      await act(async () => {
        const last = seq + lines.length;
        const read = farThread((view) => view?.caughtUp === true && view.cursor?.seq === last);
        for (const line of lines) transport.emit({ type: "thread_event", subId: sub.subId, threadId: "far", machine, line: { v: 1, seq: ++seq, at, ...line } } as unknown as HostFrame);
        transport.emit({ type: "thread_caught_up", subId: sub.subId, threadId: "far", machine, cursor: { epoch: "e1", seq } } as unknown as HostFrame);
        await read;
      });
    };
    const failThread = async () => {
      const sub = sent("subscribe_thread").findLast((f) => f.machine?.nodeId === machine.nodeId)!;
      await act(async () => {
        const failed = farThread((view) => view?.caughtUp === false);
        transport.emit({ type: "error", subId: sub.subId, code: "remote_unreachable", message: "Peer A is offline or unreachable" } as unknown as HostFrame);
        await failed;
      });
    };
    const opened = (requestId: string, runId: string, context?: string, asked = summary) => ({ type: "request.opened", requestId, runId, itemId: null, kind, summary: asked, ...(context ? { context } : {}) });
    /** The host's answer to the newest frame of this type. */
    const answer = (type: ClientFrame["type"], result: Record<string, unknown>) => act(async () => {
      const frame = sent(type).at(-1) as { readonly reqId?: string } | undefined;
      transport.emit({ type: "command_result", reqId: frame?.reqId, ...result } as unknown as HostFrame);
      await Promise.resolve();
    });
    return { host, sent, list, emitLines, failThread, opened, answer, option: (value: string) => host.querySelector<HTMLButtonElement>("[data-inbox-option='" + value + "']")!,
      submit: () => host.querySelector<HTMLButtonElement>("[data-inbox-submit]")!,
      close: () => { act(() => root.unmount()); client.close(); } };
  }

  it("shows Resend and Drop at once, then sends Drop for the thread's own request to its machine", async () => {
    const inbox = mountRemoteAsk("resend");
    // Before Peer A's thread names the request, the choices show but nothing can be sent.
    expect(inbox.host.querySelector("[data-inbox-free-text]")).toBeNull();
    expect(inbox.host.querySelector("[data-inbox-dismiss]")).toBeNull();
    expect(inbox.option("Resend").disabled).toBe(true);
    expect(inbox.option("Drop").disabled).toBe(true);
    expect(inbox.host.querySelector("[data-inbox-details-pending]")).not.toBeNull();

    await inbox.emitLines(inbox.opened("resend:r1", "r1", "Codex is not signed in."));
    expect(inbox.host.querySelector("[data-inbox-details-pending]")).toBeNull();
    expect(inbox.host.querySelector("[data-inbox-question-card='resend:r1']")?.textContent).toContain("Codex is not signed in.");
    act(() => inbox.option("Drop").click());
    await act(async () => inbox.submit().click());
    expect(inbox.sent("resolve_request")).toEqual([expect.objectContaining({ threadId: "far", requestId: "resend:r1", outcome: "dropped", machine: expect.objectContaining({ nodeId: "peer-a" }) })]);
    inbox.close();
  });

  it("does not carry a choice over to the next failed start of the same thread", async () => {
    const inbox = mountRemoteAsk("resend");
    await inbox.emitLines(inbox.opened("resend:r1", "r1"));
    act(() => inbox.option("Drop").click());
    expect(inbox.submit().disabled).toBe(false);
    await inbox.emitLines({ type: "request.resolved", requestId: "resend:r1", outcome: "resend" }, inbox.opened("resend:r2", "r2"));
    expect(inbox.host.querySelector("[data-inbox-question-card='resend:r2']")).not.toBeNull();
    expect(inbox.submit().disabled).toBe(true);
    inbox.close();
  });

  it("keeps the request being answered when the thread asks another one, then shows the next", async () => {
    const inbox = mountRemoteAsk("resend");
    await inbox.emitLines(inbox.opened("resend:r1", "r1"));
    act(() => inbox.option("Drop").click());
    // The host lists a thread's newest ask, so the item now carries the second one's words under the same id.
    const next = "Not sure the last message reached the agent. Resend or drop it?";
    await inbox.emitLines(inbox.opened("resend:r2", "r2", undefined, next));
    inbox.list(next);
    expect(inbox.host.querySelector("[data-inbox-question-card='resend:r1']")).not.toBeNull();
    expect(inbox.option("Drop").getAttribute("data-selected")).toBe("true");
    await act(async () => inbox.submit().click());
    expect(inbox.sent("resolve_request")).toEqual([expect.objectContaining({ requestId: "resend:r1", outcome: "dropped" })]);
    await inbox.emitLines({ type: "request.resolved", requestId: "resend:r1", outcome: "dropped" });
    expect(inbox.host.querySelector("[data-inbox-question-card='resend:r2']")).not.toBeNull();
    expect(inbox.host.querySelector("[data-inbox-option][data-selected='true']")).toBeNull();
    inbox.close();
  });

  it("keeps the choice, closed to sending, while the other machine's thread cannot be read", async () => {
    const inbox = mountRemoteAsk("resend");
    await inbox.emitLines(inbox.opened("resend:r1", "r1"));
    act(() => inbox.option("Drop").click());
    await inbox.failThread();
    expect(inbox.option("Drop").getAttribute("data-selected")).toBe("true");
    expect(inbox.submit().disabled).toBe(true);
    inbox.close();
  });

  it("takes an answer only for a request open in the other machine's thread", async () => {
    const inbox = mountRemoteAsk("approval");
    const resolve = (requestId: string) => currentGoat2InboxPort()!.resolve({ threadId: threadKey("far", machine), requestId, outcome: "decline" });
    // The selected ask's thread is watched, but it has not named a request yet.
    expect(await resolve("ap-1")).toMatchObject({ ok: false });
    await inbox.emitLines(inbox.opened("ap-1", "r1"));
    expect(await resolve("ap-0")).toMatchObject({ ok: false });
    expect(inbox.sent("resolve_request")).toEqual([]);
    void resolve("ap-1");
    expect(inbox.sent("resolve_request")).toEqual([expect.objectContaining({ threadId: "far", requestId: "ap-1", outcome: "decline" })]);
    inbox.close();
  });

  it("keeps a sign-in closed to answers until its thread names the request", async () => {
    const inbox = mountRemoteAsk("signin");
    const accept = () => inbox.host.querySelector<HTMLButtonElement>("[data-signin-accept]")!;
    expect(accept().disabled).toBe(true);
    await inbox.emitLines(inbox.opened("signin:codex", "r1"));
    await act(async () => accept().click());
    expect(inbox.sent("resolve_request")).toEqual([expect.objectContaining({ threadId: "far", requestId: "signin:codex", outcome: "accept" })]);
    inbox.close();
  });

  const approve = (inbox: ReturnType<typeof mountRemoteAsk>, outcome: string) => inbox.host.querySelector<HTMLButtonElement>("[data-inbox-approval-action='" + outcome + "']")!;
  const choices = [{ id: "keep", label: "Keep", consequence: "Nothing changes." }, { id: "purge", label: "Purge", consequence: "Files are deleted." }];
  const secret = { kind: "secret", label: "Deploy token", reason: "Release upload" };
  const handoff = { target: { kind: "browser", tabId: "tab-1" }, title: "Finish a step", location: "The agent's browser tab" };

  it("enables an approval once its thread names it, and sends the thread's own request to its machine", async () => {
    const inbox = mountRemoteAsk("approval");
    expect(approve(inbox, "accept").disabled).toBe(true);
    // A summary is not a dead provider: the card says its details are still to come.
    expect(inbox.host.querySelector("[data-inbox-details-pending]")).not.toBeNull();
    expect(inbox.host.textContent).not.toContain("Provider process is gone");

    await inbox.emitLines(inbox.opened("ap-1", "r1", "rm -rf build"));
    expect(inbox.host.querySelector("[data-inbox-approval-card='ap-1']")?.textContent).toContain("rm -rf build");
    expect(inbox.host.querySelector("[data-inbox-details-pending]")).toBeNull();
    await act(async () => approve(inbox, "accept").click());
    expect(inbox.sent("resolve_request")).toEqual([expect.objectContaining({ threadId: "far", requestId: "ap-1", outcome: "accept", machine: expect.objectContaining({ nodeId: "peer-a" }) })]);
    inbox.close();
  });

  it("shows a decision's options once its thread names it, and sends the choice to its machine", async () => {
    const inbox = mountRemoteAsk("decision");
    expect(inbox.host.querySelector("[data-inbox-option]")).toBeNull();
    await inbox.emitLines({ ...inbox.opened("dec-1", "r1", "The disk is full."), options: choices, recommended: "keep" });
    expect(inbox.host.querySelector("[data-inbox-decision-card='dec-1']")?.textContent).toContain("The disk is full.");
    act(() => inbox.option("purge").click());
    await act(async () => inbox.submit().click());
    expect(inbox.sent("resolve_request")).toEqual([expect.objectContaining({ threadId: "far", requestId: "dec-1", outcome: "decided", optionId: "purge", machine: expect.objectContaining({ nodeId: "peer-a" }) })]);
    inbox.close();
  });

  it("keeps the approval on screen when the thread asks for another one, then shows the next", async () => {
    const inbox = mountRemoteAsk("approval");
    await inbox.emitLines(inbox.opened("ap-1", "r1", "ls"));
    await inbox.emitLines(inbox.opened("ap-2", "r2", "rm -rf /", "Delete everything?"));
    inbox.list("Delete everything?");
    expect(inbox.host.querySelector("[data-inbox-approval-card='ap-1']")?.textContent).toContain("ls");
    await act(async () => approve(inbox, "accept").click());
    expect(inbox.sent("resolve_request")).toEqual([expect.objectContaining({ requestId: "ap-1" })]);
    await inbox.emitLines({ type: "request.resolved", requestId: "ap-1", outcome: "accept" });
    expect(inbox.host.querySelector("[data-inbox-approval-card='ap-2']")).not.toBeNull();
    inbox.close();
  });

  it("keeps a decision's choice while a newer one waits, and never carries it over", async () => {
    const inbox = mountRemoteAsk("decision");
    await inbox.emitLines({ ...inbox.opened("dec-1", "r1"), options: choices });
    act(() => inbox.option("purge").click());
    await inbox.emitLines({ ...inbox.opened("dec-2", "r2", undefined, "Delete the archive?"), options: choices });
    inbox.list("Delete the archive?");
    expect(inbox.host.querySelector("[data-inbox-decision-card='dec-1']")).not.toBeNull();
    expect(inbox.option("purge").getAttribute("data-selected")).toBe("true");
    await inbox.emitLines({ type: "request.resolved", requestId: "dec-1", outcome: "cancel" });
    expect(inbox.host.querySelector("[data-inbox-decision-card='dec-2']")).not.toBeNull();
    expect(inbox.host.querySelector("[data-inbox-option][data-selected='true']")).toBeNull();
    expect(inbox.submit().disabled).toBe(true);
    inbox.close();
  });

  it("sends a full-access escalation back to its own machine's app", async () => {
    const inbox = mountRemoteAsk("approval");
    await inbox.emitLines(inbox.opened("escalation_abc", "r1", "Send to a full-access thread"));
    expect(inbox.host.querySelector("[data-inbox-owner-only]")?.textContent).toContain("Answer this in GOAT on Peer A");
    expect(inbox.host.querySelector("[data-inbox-approval-card='escalation_abc']")?.textContent).toContain("Send to a full-access thread");
    expect(inbox.host.querySelectorAll("[data-inbox-approval-action]:not(:disabled)")).toHaveLength(0);
    inbox.close();
  });

  it("takes over a handoff with the thread's raw id and its machine", async () => {
    const inbox = mountRemoteAsk("handoff");
    await inbox.emitLines({ ...inbox.opened("ho-1", "r1"), handoff });
    const button = inbox.host.querySelector<HTMLButtonElement>("[data-handoff-take-over]")!;
    // A handoff's actions arm after the clickjacking delay (#5152).
    await vi.waitFor(() => expect(button.disabled).toBe(false), { timeout: 5_000 });
    await act(async () => button.click());
    expect(inbox.sent("handoff_take_over")).toEqual([expect.objectContaining({ threadId: "far", requestId: "ho-1", machine: expect.objectContaining({ nodeId: "peer-a" }) })]);
    inbox.close();
  });

  it("answers a secret request with the thread's raw id and its machine", async () => {
    const inbox = mountRemoteAsk("secret");
    await inbox.emitLines({ ...inbox.opened("sec-1", "r1"), secret });
    const decline = [...inbox.host.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Decline")!;
    await act(async () => decline.click());
    expect(inbox.sent("answer_secret_request")).toEqual([expect.objectContaining({ threadId: "far", requestId: "sec-1", answer: { type: "decline" }, machine: expect.objectContaining({ nodeId: "peer-a" }) })]);
    inbox.close();
  });

  it("lets another answer go after the person left the card, and keeps the key for the same one", async () => {
    const inbox = mountRemoteAsk("resend");
    await inbox.emitLines(inbox.opened("resend:r1", "r1"));
    const keys = () => inbox.sent("resolve_request").map((f) => (f as { readonly clientRequestId?: string }).clientRequestId);
    const unknown = { ok: false, error: { code: "unknown_outcome", reason: "no_answer", message: "No answer yet.", retryable: false } };
    act(() => inbox.option("Drop").click());
    await act(async () => inbox.submit().click());
    await inbox.answer("resolve_request", unknown);
    // Leaving the card loses what was typed or chosen there, so the held answer can no longer be asked for word by word.
    const reopen = async () => {
      act(() => inbox.host.querySelector<HTMLButtonElement>("[data-inbox-filter='decisions']")!.click());
      expect(inbox.host.querySelector("[data-inbox-question-card]")).toBeNull();
      act(() => inbox.host.querySelector<HTMLButtonElement>("[data-inbox-filter='all']")!.click());
      await inbox.emitLines();
    };
    await reopen();
    act(() => inbox.option("Drop").click());
    await act(async () => inbox.submit().click());
    expect(keys()[1]).toBe(keys()[0]);
    await inbox.answer("resolve_request", unknown);

    await reopen();
    act(() => inbox.option("Resend").click());
    await act(async () => inbox.submit().click());
    expect(keys()).toHaveLength(3);
    expect(keys()[2]).not.toBe(keys()[0]);
    inbox.close();
  });

  it("retries an answer whose outcome is unknown with the same command key, and holds back a different one", async () => {
    const inbox = mountRemoteAsk("resend");
    await inbox.emitLines(inbox.opened("resend:r1", "r1"));
    const keys = () => inbox.sent("resolve_request").map((f) => (f as { readonly clientRequestId?: string }).clientRequestId);
    const unknown = { ok: false, error: { code: "unknown_outcome", reason: "no_answer", message: "No answer from Peer A yet.", retryable: false } };
    act(() => inbox.option("Drop").click());
    await act(async () => inbox.submit().click());
    await inbox.answer("resolve_request", unknown);

    act(() => inbox.option("Resend").click());
    await act(async () => inbox.submit().click());
    expect(keys()).toHaveLength(1);
    expect(inbox.host.querySelector("[data-inbox-error]")?.textContent).toContain("may already have been applied");

    act(() => inbox.option("Drop").click());
    await act(async () => inbox.submit().click());
    expect(keys()).toHaveLength(2);
    expect(keys()[1]).toBe(keys()[0]);

    // A definite refusal settles it: the next try is a new command.
    await inbox.answer("resolve_request", { ok: false, error: { code: "unavailable", reason: "remote_unreachable", message: "Offline.", retryable: true } });
    await act(async () => inbox.submit().click());
    expect(keys()).toHaveLength(3);
    expect(keys()[2]).not.toBe(keys()[0]);
    inbox.close();
  });
});

describe("InboxBridge fallback watches on a host without subscribe_inbox", () => {
  it("watches the oldest remote waiting card using its machine-scoped key", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const sub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards")!;
    const machine = { nodeId: "peer-a", name: "Peer A" };
    transport.emit({ type: "card_changed", subId: sub.subId, card: makeCard("remote", 1, { status: "needs_you", openAsks: 1, machine }) });
    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(InboxBridge) })));
    expect(threadSubscriptions(transport)).toEqual([]);
    refuseInbox(transport);
    expect(transport.sent).toContainEqual(expect.objectContaining({ type: "subscribe_thread", threadId: "remote", machine }));
    expect((published.last as NonNullable<PublishedSource>).waiting).toEqual([threadKey("remote", machine)]);
    const remoteSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread")!;
    await act(async () => { transport.emit({ type: "error", subId: remoteSub.subId, code: "remote_outdated", message: "old peer" }); await new Promise((resolve) => setTimeout(resolve, 60)); });
    expect((published.last as NonNullable<PublishedSource>).outdated).toEqual([threadKey("remote", machine)]);
    expect((published.last as NonNullable<PublishedSource>).unwatched).toEqual([threadKey("remote", machine)]);
    expect(client.getSnapshot().state.threads[threadKey("remote", machine)]?.subscriptionErrorCode).toBe("remote_outdated");
    act(() => client.retryThreadView(threadKey("remote", machine)));
    expect(client.getSnapshot().state.threads[threadKey("remote", machine)]?.subscriptionErrorCode).toBeFalsy();
    act(() => root.unmount());
    client.close();
  });
  // Fleet of 100 (owner 2026-12-05, docs/lanes/goat2_fleet_scale_100.md W2): every thread waiting on the person is
  // listed and counted, with separate 200-watch limits for local and remote threads.
  it("lists and counts every waiting thread of a 100-machine fleet, watching up to 200 local and 200 remote threads", () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const watchSpy = vi.spyOn(client, "watchThread");
    transport.open();
    const sub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards",
    )!;
    let seq = 0;
    for (let i = 0; i < 205; i++) {
      transport.emit({ type: "card_changed", subId: sub.subId, card: makeCard("local-" + String(i).padStart(3, "0"), ++seq, { status: "needs_you", openAsks: 1 }) });
    }
    for (let m = 0; m < 100; m++) {
      const machine = { nodeId: "node-" + String(m).padStart(3, "0"), name: "Worker " + m };
      transport.emit({ type: "card_changed", subId: sub.subId, card: makeCard("remote-" + m, ++seq, { status: "needs_you", openAsks: 1, needsYou: { kind: "approval", summary: "Run deploy " + m } as ThreadCard["needsYou"], machine }) });
      // An old unresolved question on an otherwise recently updated thread still takes priority.
      transport.emit({ type: "card_changed", subId: sub.subId, card: makeCard("long-wait", ++seq, {
        openAsks: 1, needsYouAt: "2026-11-30T00:00:00Z", updatedAt: "2026-12-05T00:00:00Z", machine,
      }) });
      // An idle remote thread is never listed.
      transport.emit({ type: "card_changed", subId: sub.subId, card: makeCard("remote-idle-" + m, ++seq, { machine }) });
    }
    const newest = { nodeId: "node-000", name: "Worker 0" };
    transport.emit({ type: "card_changed", subId: sub.subId, card: makeCard("new-ask", ++seq, { openAsks: 1, updatedAt: "2026-12-03T00:00:00Z", machine: newest }) });
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e", cardSeq: seq } });

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const started = process.hrtime.bigint();
    act(() => {
      root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(InboxBridge) }));
    });
    const elapsed = Number(process.hrtime.bigint() - started) / 1e6;
    console.info("InboxBridge first render, 205 local + 201 remote waiting + 100 idle cards: " + elapsed.toFixed(1) + " ms");
    // Nothing is watched while the host may still serve the stream; its refusal turns the bounded watches on.
    expect(watchSpy).not.toHaveBeenCalled();
    refuseInbox(transport);

    const source = published.last as NonNullable<PublishedSource>;
    expect(source.waiting).toHaveLength(400);
    expect(watchSpy).toHaveBeenCalledTimes(400);
    expect(watchSpy.mock.calls.some(([id]) => id.startsWith(":remote:"))).toBe(true);
    const unwatched = source.unwatched ?? [];
    expect(unwatched).toHaveLength(6);
    expect(unwatched).toContain(threadKey("new-ask", newest));
    for (let m = 0; m < 100; m++) {
      expect([...source.waiting, ...unwatched]).toContain(threadKey("remote-" + m, { nodeId: "node-" + String(m).padStart(3, "0") }));
    }
    expect(unwatched.some((key) => key.includes("remote-idle"))).toBe(false);
    expect(source.cards[threadKey("remote-42", { nodeId: "node-042" })]?.needsYou?.summary).toBe("Run deploy 42");

    act(() => {
      root.unmount();
    });
    container.remove();
    client.close();
  });

  it("classifies local vs remote waiting cards without breaking waitsOnPerson", () => {
    const localWaiting = makeCard("local-1", 1, { status: "needs_you", openAsks: 1 });
    const remoteWaiting = makeCard("remote-1", 2, {
      status: "needs_you",
      openAsks: 1,
      machine: { nodeId: "remote-1", name: "Worker 001" },
    });

    expect(waitsOnPerson(localWaiting)).toBe(true);
    expect(waitsOnPerson(remoteWaiting)).toBe(true);
    expect(isRemoteCard(localWaiting)).toBe(false);
    expect(isRemoteCard(remoteWaiting)).toBe(true);
    expect(waitsOnLocalPerson(localWaiting)).toBe(true);
    expect(waitsOnLocalPerson(remoteWaiting)).toBe(false);
  });

  it("watches remote needs_you cards alongside local cards and responds to churn", () => {
    vi.useFakeTimers();
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const watchSpy = vi.spyOn(client, "watchThread");
    transport.open();

    const sub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards",
    )!;
    transport.emit({
      type: "card_changed",
      subId: sub.subId,
      card: makeCard("local-wait-1", 1, { status: "needs_you", openAsks: 1 }),
    });
    for (let i = 1; i <= 50; i++) {
      transport.emit({
        type: "card_changed",
        subId: sub.subId,
        card: makeCard(`remote-wait-${i}`, i + 1, {
          status: "needs_you",
          openAsks: 1,
          machine: { nodeId: `remote-${i}`, name: `Worker ${i}` },
        }),
      });
    }
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e", cardSeq: 51 } });

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(InboxBridge),
        }),
      );
    });
    refuseInbox(transport);

    const threadSubs = transport.sent.filter(
      (f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread",
    );
    expect(watchSpy).toHaveBeenCalledTimes(51);
    expect(watchSpy).toHaveBeenCalledWith("local-wait-1");
    expect(threadSubs).toHaveLength(51);
    expect(threadSubs.filter((f) => f.machine)).toHaveLength(50);

    // New remote waiting cards are watched without restarting existing watches.
    act(() => {
      for (let i = 51; i <= 60; i++) {
        transport.emit({
          type: "card_changed",
          subId: sub.subId,
          card: makeCard(`remote-wait-${i}`, i + 1, {
            status: "needs_you",
            openAsks: 2,
            machine: { nodeId: `remote-${i}`, name: `Worker ${i}` },
          }),
        });
      }
      vi.advanceTimersByTime(200);
    });

    expect(watchSpy).toHaveBeenCalledTimes(61);
    expect(transport.sent.filter((f) => f.type === "subscribe_thread")).toHaveLength(61);

    act(() => {
      root.unmount();
    });
    container.remove();
    client.close();
  });

  it("subscribes to SubscribeInbox (acceptParts), drops local per-thread watch cap, reassembles split snapshots, and cleans up on reconnect/unmount (B-F09)", () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const cardsSub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards",
    )!;
    for (let i = 0; i < 210; i++) {
      transport.emit({
        type: "card_changed",
        subId: cardsSub.subId,
        card: makeCard(`local-${i}`, i + 1, { status: "needs_you", openAsks: 1 }),
      });
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(InboxBridge),
        }),
      );
    });

    const inboxSubs = () =>
      transport.sent.filter(
        (f): f is Extract<ClientFrame, { type: "subscribe_inbox" }> => f.type === "subscribe_inbox",
      );
    expect(inboxSubs()).toHaveLength(1);
    expect(inboxSubs()[0]).toMatchObject({ type: "subscribe_inbox", acceptParts: true });
    const firstInboxSubId = inboxSubs()[0]!.subId;

    // Deliver a 2-part split snapshot with 210 items including a parent-routed item
    const makeInboxItem = (index: number) => ({
      id: `pending:local-${index}:req-${index}`,
      source: "pending_request" as const,
      kind: "question" as const,
      counted: index > 0,
      dock: { threadId: `local-${index}`, requestId: `req-${index}` },
      from: { threadId: `local-${index}`, threadTitle: `Local ${index}` },
      title: `Question ${index}`,
      context: "",
      options: [],
      recommended: null,
      expiresAt: null,
      status: "open" as const,
      answer: null,
      answeredBy: null,
      createdAt: "2026-12-06T01:00:00Z",
      updatedAt: "2026-12-06T01:00:00Z",
      humanRequired: index > 0,
      routedTo: (index === 0 ? "parent" : "person") as "parent" | "person",
      pending: { threadId: `local-${index}`, requestId: `req-${index}`, questions: [] },
    });
    const part0 = Array.from({ length: 105 }, (_, i) => makeInboxItem(i));
    const part1 = Array.from({ length: 105 }, (_, i) => makeInboxItem(i + 105));

    act(() => {
      transport.emit({
        type: "inbox",
        subId: firstInboxSubId,
        items: part0,
        part: { snapshotId: "snap-1", index: 0, last: false },
      });
    });
    // Not committed until last part arrives
    expect((published.last as { inbox?: { loaded: boolean } } | null)?.inbox).toBeNull();

    act(() => {
      transport.emit({
        type: "inbox",
        subId: firstInboxSubId,
        items: part1,
        part: { snapshotId: "snap-1", index: 1, last: true },
      });
    });

    const source = published.last as NonNullable<PublishedSource> & {
      inbox?: { loaded: boolean; items: ReadonlyArray<{ routedTo?: string }> } | null;
    };
    expect(source.inbox?.loaded).toBe(true);
    expect(source.inbox?.items).toHaveLength(210);
    expect(source.inbox?.items[0]?.routedTo).toBe("parent");
    // Local threads are served by SubscribeInbox — zero local waiting or unwatched cap loss
    expect(source.waiting).toEqual([]);
    expect(source.unwatched ?? []).toEqual([]);

    // Reconnect re-subscribes cleanly with a new subId
    act(() => {
      transport.state = "closed";
      for (const cb of (transport as unknown as { states: Set<(s: ConnectionState) => void> }).states) cb("closed");
      transport.open();
    });
    expect(inboxSubs()).toHaveLength(2);
    const secondInboxSubId = inboxSubs()[1]!.subId;
    expect(secondInboxSubId).not.toBe(firstInboxSubId);

    // Unmount sends unsubscribe for the active inbox subscription
    act(() => {
      root.unmount();
    });
    expect(transport.sent).toContainEqual({ type: "unsubscribe", subId: secondInboxSubId });
    container.remove();
    client.close();
  });

  it("resyncs SubscribeInbox on out-of-order split part or store_error and falls back cleanly on not_available", () => {
    vi.useFakeTimers();
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();

    const received: Array<{ loaded: boolean; unavailable: string | null; count: number }> = [];
    const stop = client.watchInbox((feed) => {
      received.push({ loaded: feed.loaded, unavailable: feed.unavailable, count: feed.items.length });
    });

    const inboxSubs = () =>
      transport.sent.filter(
        (f): f is Extract<ClientFrame, { type: "subscribe_inbox" }> => f.type === "subscribe_inbox",
      );
    expect(inboxSubs()).toHaveLength(1);
    const sub1 = inboxSubs()[0]!.subId;

    // Out-of-order split part (index 1 without index 0) triggers bounded resync
    transport.emit({
      type: "inbox",
      subId: sub1,
      items: [],
      part: { snapshotId: "bad-snap", index: 1, last: true },
    });
    expect(transport.sent).toContainEqual({ type: "unsubscribe", subId: sub1 });
    vi.advanceTimersByTime(30);
    expect(inboxSubs()).toHaveLength(2);
    const sub2 = inboxSubs()[1]!.subId;

    // store_error triggers bounded resync
    transport.emit({ type: "error", subId: sub2, code: "store_error", message: "transient" });
    vi.advanceTimersByTime(60);
    expect(inboxSubs()).toHaveLength(3);
    const sub3 = inboxSubs()[2]!.subId;

    // not_available publishes unavailable once and stops retrying
    transport.emit({ type: "error", subId: sub3, code: "not_available", message: "older host" });
    vi.advanceTimersByTime(500);
    expect(inboxSubs()).toHaveLength(3);
    expect(received.at(-1)).toEqual({ loaded: false, unavailable: "older host", count: 0 });

    stop();
    client.close();
    vi.useRealTimers();
  });
});
