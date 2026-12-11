// An open remote thread whose machine could not be reached (owner bug 2026-12-11: a long-open thread on mbp-hub went
// blank with "mbp-hub is offline or unreachable" while mbp-hub was online, until the person switched threads): the view
// keeps its lines and subscribes again from its cursor on its own, after a backoff or as soon as the machine is linked
// again; any other refusal still waits for the person.
import { describe, expect, it, vi } from "vitest";
import type { ClientFrame, HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { CARD_PUBLISH_MS } from "../clientSharedTypes.ts";
import { memoryStorage } from "../outbox.ts";
import { threadKey } from "../threadIdentity.ts";
import { HostClientCore } from "./core.ts";
import type { HostClientPlatform, HostClientTransport } from "./platform.ts";

type Pending = { readonly run: () => void; readonly ms: number; cleared: boolean; fired: boolean };
type Subscribe = Extract<ClientFrame, { type: "subscribe_thread" }>;

const MACHINE = { nodeId: "mbp-hub", name: "mbp-hub" };
const OFFLINE = "mbp-hub is offline or unreachable";

function setup(cardPatch: Record<string, unknown> = {}) {
  const sent: ClientFrame[] = [];
  let deliver: (frame: HostFrame) => void = () => {};
  const transport: HostClientTransport = {
    state: "open",
    send: (frame) => { sent.push(frame); },
    onFrame: (cb) => { deliver = cb; return () => {}; },
    onState: () => () => {},
    close: () => {},
  };
  const timers: Pending[] = [];
  const platform = {
    timers: {
      setTimeout: (run: () => void, ms: number) => { const timer: Pending = { run, ms, cleared: false, fired: false }; timers.push(timer); return timer; },
      clearTimeout: (handle: unknown) => { (handle as Pending).cleared = true; },
    },
    queueMicrotask: (run: () => void) => run(),
    hasAnimationFrames: () => false,
    requestAnimationFrame: vi.fn<(run: () => void) => number>(() => 0),
    cancelAnimationFrame: vi.fn<(handle: number) => void>(),
    documentHidden: () => false,
    perfHook: () => undefined,
    monotonicNow: () => 0,
    recordSendTrace: vi.fn<HostClientPlatform["recordSendTrace"]>(),
    sendTraceDigest: (id: string) => `digest:${id}`,
    recordCardsReset: vi.fn<HostClientPlatform["recordCardsReset"]>(),
    hostHttpBase: () => "http://host.test",
    sanitizeProviders: () => [],
    remoteThreadContextError: () => null,
    remoteProviderFlowsOutdatedError: vi.fn<HostClientPlatform["remoteProviderFlowsOutdatedError"]>(),
    botSessionThreadId: vi.fn<HostClientPlatform["botSessionThreadId"]>(() => "bot-thread"),
    computerUseStopped: vi.fn<HostClientPlatform["computerUseStopped"]>(),
    warn: vi.fn(),
    error: vi.fn(),
  } satisfies HostClientPlatform;
  const client = new HostClientCore(transport, { outbox: memoryStorage(), cache: null, demo: null, platform });
  const emit = (frame: unknown) => deliver(frame as HostFrame);
  const subscribes = () => sent.filter((f): f is Subscribe => f.type === "subscribe_thread");
  /** The armed timers that are not the card publish cadence, not yet fired or cleared. */
  const retries = () => timers.filter((t) => !t.cleared && !t.fired && t.ms !== CARD_PUBLISH_MS);
  const fire = (timer: Pending) => { timer.fired = true; timer.run(); };
  const flushCards = () => { for (const t of timers) if (!t.cleared && !t.fired && t.ms === CARD_PUBLISH_MS) fire(t); };

  // A caught-up view of a thread on mbp-hub with two lines.
  const card = { id: "t1", kind: "thread", title: "Remote", status: "idle", cardSeq: 1, updatedAt: "2026-12-11T00:00:00Z", machine: MACHINE, ...cardPatch } as unknown as ThreadCard;
  emit({ type: "card_changed", subId: "cards-1", card });
  emit({ type: "cards_caught_up", subId: "cards-1", cursor: null });
  flushCards();
  const key = threadKey("t1", MACHINE);
  const stop = client.watchThread(key);
  const first = subscribes().at(-1)!;
  expect(first).toMatchObject({ threadId: "t1", machine: MACHINE });
  const line = (seq: number) => ({ v: 1, seq, at: "2026-12-11T00:00:00Z", type: "thread.changed", changes: {} });
  emit({ type: "thread_event_batch", subId: first.subId, threadId: "t1", machine: MACHINE, lines: [line(1), line(2)] });
  emit({ type: "thread_caught_up", subId: first.subId, threadId: "t1", machine: MACHINE, cursor: { epoch: "e", seq: 2 } });
  const view = () => client.getSnapshot().state.threads[key]!;
  expect(view()).toMatchObject({ caughtUp: true, subscriptionError: null });
  return { client, sent, emit, subscribes, retries, fire, flushCards, card, key, stop, first, view, line };
}

describe("remote thread view recovery", () => {
  it("keeps the lines and resumes from the cursor after an unreachable machine's refusal, then clears the error", () => {
    const { emit, subscribes, retries, fire, view, first, line } = setup();
    emit({ type: "error", subId: first.subId, code: "remote_unreachable", message: OFFLINE });
    expect(view()).toMatchObject({ subscriptionError: OFFLINE, subscriptionErrorCode: "remote_unreachable" });
    expect(view().lines.map((l) => l.seq)).toEqual([1, 2]);

    const [retry] = retries();
    expect(retry?.ms).toBe(1_000);
    fire(retry!);
    const resumed = subscribes().at(-1)!;
    expect(resumed.subId).not.toBe(first.subId);
    expect(resumed).toMatchObject({ threadId: "t1", machine: MACHINE, after: { epoch: "e", seq: 2 } });
    // While it resumes, the lines stay and the notice stays until the host catches the view up.
    expect(view().lines.map((l) => l.seq)).toEqual([1, 2]);
    expect(view().subscriptionError).toBe(OFFLINE);

    emit({ type: "thread_event", subId: resumed.subId, threadId: "t1", machine: MACHINE, line: line(3) });
    emit({ type: "thread_caught_up", subId: resumed.subId, threadId: "t1", machine: MACHINE, cursor: { epoch: "e", seq: 3 } });
    expect(view()).toMatchObject({ caughtUp: true, subscriptionError: null, subscriptionErrorCode: null });
    expect(view().lines.map((l) => l.seq)).toEqual([1, 2, 3]);
    expect(retries()).toEqual([]);
  });

  it("backs off while the machine stays away and tries at once when its cards start over", () => {
    const { emit, subscribes, retries, fire, flushCards, card, view, first } = setup();
    emit({ type: "error", subId: first.subId, code: "remote_unreachable", message: OFFLINE });
    fire(retries()[0]!);
    const second = subscribes().at(-1)!;
    emit({ type: "error", subId: second.subId, code: "remote_unreachable", message: OFFLINE });
    // A machine that stays away keeps its clear, recoverable notice; the next attempt waits longer.
    expect(view()).toMatchObject({ subscriptionError: OFFLINE, caughtUp: false });
    expect(retries().map((t) => t.ms)).toEqual([2_000]);

    // The machine is linked again (its cards start over): the waiting view tries now instead of after the wait, as
    // soon as its card is back (a machine's reset drops its cards until they replay).
    const count = subscribes().length;
    emit({ type: "cards_reset", subId: "cards-1", machine: MACHINE });
    emit({ type: "card_changed", subId: "cards-1", card: { ...card, cardSeq: 2 } });
    emit({ type: "cards_caught_up", subId: "cards-1", cursor: null });
    flushCards();
    expect(subscribes().length).toBe(count + 1);
    expect(subscribes().at(-1)).toMatchObject({ threadId: "t1", machine: MACHINE, after: { epoch: "e", seq: 2 } });
    expect(retries()).toEqual([]);
  });

  it("leaves other refusals and closed views to the person", () => {
    const { emit, subscribes, retries, view, first, stop, client, key } = setup();
    emit({ type: "error", subId: first.subId, code: "remote_outdated", message: "mbp-hub runs an older GOAT 2" });
    expect(view().subscriptionErrorCode).toBe("remote_outdated");
    expect(retries()).toEqual([]);

    // An unreachable view the person closes stops retrying.
    client.retryThreadView(key);
    const fresh = subscribes().at(-1)!;
    expect(fresh.after).toBeNull();
    emit({ type: "error", subId: fresh.subId, code: "remote_unreachable", message: OFFLINE });
    const [pending] = retries();
    expect(pending).toBeDefined();
    const count = subscribes().length;
    stop();
    expect(pending!.cleared).toBe(true);
    expect(subscribes().length).toBe(count);
  });

  it("resumes with the lines kept when the person presses Retry on an unreachable machine", () => {
    const { emit, subscribes, retries, view, first, client, key } = setup();
    emit({ type: "error", subId: first.subId, code: "remote_unreachable", message: OFFLINE });
    const [pending] = retries();
    client.retryThreadView(key);
    expect(pending!.cleared).toBe(true);
    expect(subscribes().at(-1)).toMatchObject({ threadId: "t1", machine: MACHINE, after: { epoch: "e", seq: 2 } });
    expect(view().lines.map((l) => l.seq)).toEqual([1, 2]);
  });

  it("keeps a finished thread's lines when its kept window holds no question (no fresh replay while unreachable)", () => {
    // A long-open thread's live window is trimmed, so its question can fall out of it; a fresh replay would empty the
    // view on every attempt while the machine stays away.
    const { emit, subscribes, retries, fire, view, first } = setup({ latestRunOutcome: "completed", activeRunId: null });
    emit({ type: "error", subId: first.subId, code: "remote_unreachable", message: OFFLINE });
    fire(retries()[0]!);
    expect(subscribes().at(-1)).toMatchObject({ threadId: "t1", after: { epoch: "e", seq: 2 } });
    expect(view()).toMatchObject({ subscriptionError: OFFLINE });
    expect(view().lines.map((l) => l.seq)).toEqual([1, 2]);
  });

  it("ends each refused attempt's replay-rule check, and the open view's on close", () => {
    const { client, emit, subscribes, retries, fire, first, stop } = setup();
    const resumed = () => (client as unknown as { resumedSubs: Set<string> }).resumedSubs;
    emit({ type: "error", subId: first.subId, code: "remote_unreachable", message: OFFLINE });
    for (let attempt = 0; attempt < 3; attempt++) {
      fire(retries()[0]!);
      const sub = subscribes().at(-1)!;
      expect([...resumed()]).toEqual([sub.subId]);
      emit({ type: "error", subId: sub.subId, code: "remote_unreachable", message: OFFLINE });
      expect(resumed().size).toBe(0);
    }
    fire(retries()[0]!);
    expect(resumed().size).toBe(1);
    stop();
    expect(resumed().size).toBe(0);
  });
});
