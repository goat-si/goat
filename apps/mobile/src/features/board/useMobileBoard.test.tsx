// @vitest-environment jsdom
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import * as Queue from "effect/Queue";
import { AsyncResult } from "effect/reactivity";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const f = vi.hoisted(() => ({ v2: false, resolve: false, supported: true, native: true, client: {} as Record<string, unknown>, attach: vi.fn(), apply: vi.fn(), drain: vi.fn(), detach: vi.fn(), markRead: vi.fn(), events: [] as unknown[], actions: [] as unknown[] }));
vi.mock("../../connection/runtime", () => ({ connectionAtomRuntime: { atom: () => ({}) } }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: { get: () => AsyncResult.success(f.client), subscribe: () => () => {} } }));
vi.mock("../../state/goat2PhoneCapabilities", () => ({ GOAT2_PHONE_CAPABILITY_BOARD_WS: "board_ws/1", GOAT2_PHONE_CAPABILITY_BOARD_WS_V2: "board_ws/2", GOAT2_PHONE_CAPABILITY_BOARD_RESOLVE: "board_resolve/1", useGoat2PhoneCapabilities: () => ({ loaded: true, capabilities: f.supported ? ["board_ws/1", ...(f.v2 ? ["board_ws/2"] : []), ...(f.resolve ? ["board_resolve/1"] : [])] : [] }) }));
vi.mock("../../connection/board-core", () => ({ BOARD_LOCAL_MACHINE: "local", resolveBoardCoreNative: async () => f.native ? {} : null, createBoardCoreSession: () => ({ attach: f.attach, apply: f.apply, drain: f.drain, detach: f.detach, markRead: f.markRead }) }));
const randomUUID = vi.hoisted(() => vi.fn(() => "uuid"));
vi.mock("expo-crypto", () => ({ randomUUID }));
import { useMobileBoard, useMobileBoardPeek, type MobileBoardController } from "./useMobileBoard";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
const environmentId = EnvironmentId.make("env");
const threadId = ThreadId.make("owner");
const patch = { full: true, summary: { highWaterSeq: 1, epoch: "e" }, events: [{ eventId: "native" }] };
const summary = { boardId: "brd_owner" };

beforeEach(() => {
  randomUUID.mockReset();
  f.v2 = false; f.resolve = false; f.supported = true; f.native = true; f.events = []; f.actions = [];
  f.attach.mockReset().mockReturnValue({ ok: true, value: patch });
  f.apply.mockReset().mockReturnValue({ ok: true, value: { applied: true } });
  f.drain.mockReset().mockReturnValue({ ok: true, value: patch });
  f.detach.mockReset().mockReturnValue({ ok: true, value: true });
  f.markRead.mockReset().mockReturnValue({ ok: true, value: true });
  f.client = {
    "goat2.subscribeBoard": () => Stream.concat(Stream.fromIterable(f.events), Stream.never),
    "goat2.boardAction": (input: { action: string }) => {
      f.actions.push(input);
      switch (input.action) {
        case "read": return Effect.succeed({ action: "read", result: { boardId: "brd_owner", epoch: "e", events: [], highWater: 0, retainedFromSeq: 0, nextAfterSeq: 0, more: false } });
        case "channel": return Effect.succeed({ action: "channel", result: { channelsRevision: 3, channels: [{ name: "release", archived: true }] } });
        case "members": return Effect.succeed({ action: "members", result: { boardId: "brd_owner", members: [] } });
        case "plan_read": return Effect.succeed({ action: "plan_read", result: { plan: {} } });
        case "summary": return Effect.succeed({ action: "summary", boardId: "brd_owner" });
        case "post": return Effect.fail({ reason: "read_only", message: "read only" });
        case "plan_update": return Effect.fail({ reason: "plan_conflict", message: "conflict" });
        default: return Effect.succeed({ action: input.action });
      }
    },
  };
});
async function mount(peek = false, owner = threadId) {
  let board: MobileBoardController | undefined;
  let view: ReturnType<typeof useMobileBoardPeek> | undefined;
  function Probe() { if (peek) view = useMobileBoardPeek({ environmentId, ownerThreadId: owner, enabled: true }); else board = useMobileBoard({ environmentId, threadId: owner, enabled: true }); return null; }
  const root = createRoot(document.createElement("div"));
  await act(async () => { root.render(<Probe />); });
  return { board: () => board!, peek: () => view!, unmount: () => act(() => root.unmount()) };
}
describe("useMobileBoard", () => {
  it("shares the subscription and native projection until the last mount leaves", async () => {
    let emit: ((event: unknown) => void) | undefined;
    const subscribe = vi.fn(() => Stream.callback(queue => Effect.sync(() => {
      emit = event => { Queue.offerUnsafe(queue, event); };
      emit({ type: "subscribed", subscription: { boardId: "brd_owner", afterSeq: 0, summary } });
    })));
    f.client["goat2.subscribeBoard"] = subscribe;
    const first = await mount();
    const second = await mount();
    expect(subscribe).toHaveBeenCalledOnce();
    expect(f.attach).toHaveBeenCalledOnce();
    first.unmount();
    expect(f.detach).not.toHaveBeenCalled();
    await act(async () => { emit!({ type: "update", update: { type: "member", membership: {} } }); });
    expect(f.apply).toHaveBeenCalledOnce();
    expect(second.board().state.status).toBe("ready");
    second.unmount();
    expect(f.detach).toHaveBeenCalledOnce();
  });
  it("is off without capability or the native bridge", async () => {
    f.supported = false; const first = await mount(); expect(first.board().state.status).toBe("off"); first.unmount();
    f.v2 = false; f.supported = true; f.native = false; const second = await mount(); expect(second.board().state.status).toBe("off"); second.unmount();
  });
  it("stays subscribed with none when the board does not exist", async () => {
    f.events = [{ type: "subscribed", subscription: { boardId: "brd_owner", afterSeq: 0 } }];
    const result = await mount(); expect(result.board().state.status).toBe("none"); expect(f.attach).not.toHaveBeenCalled(); result.unmount();
  });
  it("remembers a board when its subscription fails", async () => {
    f.client["goat2.subscribeBoard"] = () => Stream.concat(
      Stream.make({ type: "subscribed", subscription: { boardId: "brd_owner", afterSeq: 0, summary } }),
      Stream.fail({ message: "disconnected" }),
    );
    const result = await mount();
    expect(result.board().state).toMatchObject({ status: "error", boardKnown: true });
    result.unmount();
  });
  it("applies buffered updates to native, renders the full patch unchanged and detaches", async () => {
    f.events = [{ type: "subscribed", subscription: { boardId: "brd_owner", afterSeq: 0, summary } }, { type: "update", update: { type: "member", membership: {} } }];
    const result = await mount();
    expect(result.board().state).toEqual({ status: "ready", patch });
    if (result.board().state.status === "ready") expect((result.board().state as { patch: unknown }).patch).toBe(patch);
    expect(f.apply).toHaveBeenCalledOnce(); expect(f.drain).toHaveBeenCalledWith(expect.anything(), 0);
    result.unmount(); expect(f.detach).toHaveBeenCalledOnce();
  });
  it("returns host refusal reasons for post and plan changes", async () => {
    const result = await mount();
    await expect(result.board().post({ kind: "answer", text: "hi" })).resolves.toMatchObject({ ok: false, code: "read_only" });
    await expect(result.board().updatePlan({ expectedRevision: 1, outcomes: [] })).resolves.toMatchObject({ ok: false, code: "plan_conflict" });
    result.unmount();
  });
  it("detaches and reads a fresh snapshot after the projector rejects an update", async () => {
    vi.useFakeTimers();
    f.events = [{ type: "subscribed", subscription: { boardId: "brd_owner", afterSeq: 0, summary } }, { type: "update", update: { type: "member", membership: {} } }];
    f.apply.mockReturnValueOnce({ ok: false, rejection: { code: "revision_gap", message: "gap" } });
    const result = await mount();
    expect(f.detach).toHaveBeenCalledOnce();
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(f.attach).toHaveBeenCalledTimes(2);
    expect(result.board().state.status).toBe("ready");
    result.unmount(); vi.useRealTimers();
  });
  it("resubscribes after a resync frame", async () => {
    vi.useFakeTimers();
    let subscriptions = 0;
    f.client["goat2.subscribeBoard"] = () => {
      subscriptions++;
      return Stream.concat(Stream.fromIterable(subscriptions === 1 ? [
        { type: "subscribed", subscription: { boardId: "brd_owner", afterSeq: 0, summary } },
        { type: "update", update: { type: "resync", error: { message: "gap" } } },
      ] : [{ type: "subscribed", subscription: { boardId: "brd_owner", afterSeq: 0, summary } }]), Stream.never);
    };
    const result = await mount();
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(subscriptions).toBe(2);
    expect(result.board().state.status).toBe("ready");
    result.unmount(); vi.useRealTimers();
  });
  it("peek reports a missing board without reading its plan or members", async () => {
    const result = await mount(true); expect(result.peek()).toMatchObject({ status: "ready", summary: null, plan: null, members: [] });
    expect(f.actions).toHaveLength(1); result.unmount();
  });
  it("peek reads the board again after a join succeeds, and not after a refusal", async () => {
    const result = await mount(true);
    expect(f.actions.map((item) => (item as { action: string }).action)).toEqual(["summary"]);
    await act(async () => { await expect(result.peek().joinThread(ThreadId.make("worker"))).resolves.toEqual({ ok: true }); });
    expect(f.actions.map((item) => (item as { action: string }).action)).toEqual(["summary", "join_thread", "summary"]);
    f.client["goat2.boardAction"] = (input: { action: string }) => { f.actions.push(input); return Effect.fail({ reason: "read_only", message: "read only" }); };
    f.actions = [];
    await act(async () => { await expect(result.peek().joinThread(ThreadId.make("worker"))).resolves.toMatchObject({ ok: false, code: "read_only" }); });
    expect(f.actions.map((item) => (item as { action: string }).action)).toEqual(["join_thread"]);
    result.unmount();
  });
  it("reuses an implicit post id across lost replies and rotates after success or editing", async () => {
    let serial = 0;
    randomUUID.mockImplementation(() => `id-${++serial}`);
    const ids: string[] = [];
    let accepted = false;
    f.client["goat2.boardAction"] = ({ input }: { input: { clientRequestId: string } }) => {
      ids.push(input.clientRequestId);
      return accepted ? Effect.succeed({ action: "post" }) : Effect.fail({ reason: "timeout" });
    };
    const result = await mount();
    const post = result.board().post;
    const message = { kind: "answer", text: "go", to: ["a"], replyTo: "ask" } as const;
    await post(message);
    await post({ ...message, to: ["b"] });
    accepted = true;
    await post({ ...message });
    accepted = false;
    await post(message);
    await post({ ...message, text: "edited" });
    await post(message);
    await post({ ...message, urgent: true });
    await post({ ...message, replyTo: "other" });
    await post({ ...message, kind: "instruction" });
    result.unmount();
    expect(ids).toEqual(["id-1", "id-2", "id-1", "id-3", "id-4", "id-5", "id-6", "id-7", "id-8"]);
  });

  it("does not let a late success retire the edited post's retry id", async () => {
    let serial = 0;
    randomUUID.mockImplementation(() => `id-${++serial}`);
    const ids: string[] = [];
    let accept!: () => void;
    const first = new Promise<void>(resolve => { accept = resolve; });
    f.client["goat2.boardAction"] = ({ input }: { input: { clientRequestId: string } }) => {
      ids.push(input.clientRequestId);
      return ids.length === 1 ? Effect.promise(async () => { await first; return { action: "post" }; })
        : Effect.fail({ reason: "timeout" });
    };
    const result = await mount();
    const post = result.board().post;
    const pending = post({ kind: "answer", text: "first" });
    await post({ kind: "answer", text: "second" });
    accept();
    await pending;
    await post({ kind: "answer", text: "second" });
    result.unmount();
    expect(ids).toEqual(["id-1", "id-2", "id-2"]);
  });

  it("retains implicit ids across a resubscribe but not a replacement board", async () => {
    let serial = 0;
    randomUUID.mockImplementation(() => `id-${++serial}`);
    f.events = [{ type: "subscribed", subscription: { boardId: "brd_owner", afterSeq: 0, summary } }];
    const result = await mount();
    const message = { kind: "answer", text: "go" } as const;
    await result.board().post(message);
    await act(async () => result.board().retry());
    await result.board().post(message);
    f.drain.mockReturnValue({ ok: true, value: { ...patch, summary: { ...patch.summary, epoch: "replacement" } } });
    await act(async () => result.board().retry());
    await result.board().post(message);
    result.unmount();
    const posts = f.actions.filter((item) => (item as { action: string }).action === "post") as Array<{ input: { clientRequestId: string } }>;
    expect(posts.map(item => item.input.clientRequestId)).toEqual(["id-1", "id-1", "id-2"]);
  });

  it("posts with the caller's clientRequestId so a retry repeats the same post", async () => {
    f.client["goat2.boardAction"] = (input: { action: string }) => { f.actions.push(input); return Effect.succeed({ action: input.action }); };
    const result = await mount();
    await result.board().post({ kind: "instruction", text: "go", to: ["m-a"], clientRequestId: "stable-id" });
    await result.board().post({ kind: "instruction", text: "go", to: ["m-a"] });
    const posts = f.actions.filter((item) => (item as { action: string }).action === "post") as Array<{ input: { clientRequestId: string } }>;
    expect(posts.map((item) => item.input.clientRequestId)).toEqual(["stable-id", "uuid"]);
    result.unmount();
  });
});

it("opts in to v2, attaches archived channels, and sends typed links with a distinct retry key", async () => {
  f.v2 = true;
  const assignment = { id: "o1", text: "Before", channel: "release", members: ["@qa"] };
  f.drain.mockReturnValue({ ok: true, value: { ...patch, outcomes: [{ ...assignment, status: "working", latestSeq: 8 }] } });
  const subscribe = vi.fn(() => Stream.concat(Stream.make({ type: "subscribed", subscription: { boardId: "brd_owner", afterSeq: 0, summary } }), Stream.never));
  f.client["goat2.subscribeBoard"] = subscribe;
  const view = await mount();
  expect(subscribe).toHaveBeenCalledWith({ boardId: "brd_owner", v2: true });
  expect(f.actions).toContainEqual({ action: "channel", input: { boardId: "brd_owner", op: "list", includeArchived: true } });
  expect(JSON.parse(f.attach.mock.calls[0]![1])).toMatchObject({ summary: { channelsRevision: 3 }, channels: [{ name: "release", archived: true }] });
  randomUUID.mockReturnValueOnce("first").mockReturnValueOnce("second");
  const post = { kind: "instruction" as const, text: "Ship", outcomeId: "o1" };
  await view.board().post(post);
  await view.board().post({ ...post, channel: "release" });
  expect(f.actions.at(-1)).toMatchObject({ input: { channel: "release", outcomeId: "o1", clientRequestId: "second" } });
  await view.board().updatePlan({ expectedRevision: 2, outcomes: [{ id: "o1", text: "After" }] });
  expect(f.actions.at(-1)).toEqual({ action: "plan_update", input: {
    boardId: "brd_owner", expectedRevision: 2, outcomes: [{ ...assignment, text: "After" }],
  } });
  view.unmount();
});

it("requires forwarding support and scopes remote watches, actions and projection to the peer", async () => {
  const owner = ThreadId.make("goat2-remote:peer:owner");
  const machine = { nodeId: "peer", name: "peer" };
  const subscribe = vi.fn(() => Stream.concat(Stream.make({ type: "subscribed", subscription: { boardId: "brd_owner", afterSeq: 0, summary } }), Stream.never));
  f.client["goat2.subscribeBoard"] = subscribe;
  const legacy = await mount(false, owner);
  expect(legacy.board().state.status).toBe("off");
  expect(subscribe).not.toHaveBeenCalled();
  legacy.unmount();
  f.client["goat2.remoteBoard"] = () => Stream.make(true);
  const localAction = f.client["goat2.boardAction"] as (input: unknown) => unknown;
  const action = vi.fn((input: { action: unknown }) => localAction(input.action));
  f.client["goat2.boardAction"] = action;
  const remote = await mount(false, owner);
  try {
    expect(subscribe).toHaveBeenCalledWith({ boardId: "brd_owner", machine });
    expect(f.attach).toHaveBeenCalledWith(expect.objectContaining({ boardId: "brd_owner", machineId: "peer" }), expect.any(String));
    await remote.board().post({ kind: "answer", text: "remote" });
    expect(action).toHaveBeenCalledTimes(4);
    for (const [call] of action.mock.calls) expect(call).toMatchObject({ machine });
    expect(action).toHaveBeenCalledWith({ machine, action: expect.objectContaining({ action: "post" }) });
  } finally { remote.unmount(); }
});

it("targets remote peeks and joins with raw ids and refuses cross-machine joins", async () => {
  const machine = { nodeId: "my:peer", name: "my:peer" };
  const call = vi.fn(({ action }: { action: { action: string } }) => Effect.succeed({ action: action.action }));
  f.client["goat2.remoteBoard"] = () => Stream.make(true);
  f.client["goat2.boardAction"] = call;
  const result = await mount(true, ThreadId.make("goat2-remote:my%3Apeer:owner"));
  try {
    expect(call).toHaveBeenCalledWith({ machine, action: { action: "summary", boardId: "brd_owner" } });
    await expect(result.peek().joinThread(ThreadId.make("local"))).resolves.toMatchObject({ ok: false, code: "conflicting_machine" });
    expect(call).toHaveBeenCalledOnce();
    await act(async () => { await result.peek().joinThread(ThreadId.make("goat2-remote:my%3Apeer:worker")); });
    expect(call).toHaveBeenCalledWith({ machine, action: { action: "join_thread", boardId: "brd_owner", threadId: "worker" } });
  } finally { result.unmount(); }
});

describe("Needs-you resolve", () => {
  it("reads departed members and feeds the pages' resolutions to the projector as receipts", async () => {
    const receipt = { eventId: "e1", memberId: "bmb_owner", state: "resolved", updatedAt: "2026-12-18T00:00:00Z" };
    const base = f.client["goat2.boardAction"] as (input: { action: string }) => unknown;
    f.client["goat2.boardAction"] = (input: { action: string }) => input.action === "read"
      ? (f.actions.push(input), Effect.succeed({ action: "read", result: { boardId: "brd_owner", epoch: "e", events: [], highWater: 1, retainedFromSeq: 0, nextAfterSeq: 1, more: false, resolvedReceipts: [receipt] } }))
      : base(input);
    f.events = [{ type: "subscribed", subscription: { boardId: "brd_owner", afterSeq: 0, summary } }];
    const result = await mount();
    expect(f.actions).toContainEqual({ action: "members", input: { boardId: "brd_owner", includeInactive: true } });
    const snapshot = JSON.parse(f.attach.mock.calls[0]![1] as string);
    expect(snapshot.receipts).toEqual([receipt]);
    expect(snapshot.read.resolvedReceipts).toBeUndefined();
    result.unmount();
  });

  it("resolves each event with ack, applies the answered receipt, and refuses without the capability", async () => {
    const receipt = (eventId: string) => ({ eventId, memberId: "bmb_owner", state: "resolved", updatedAt: "2026-12-18T00:00:00Z" });
    const base = f.client["goat2.boardAction"] as (input: { action: string; input?: { eventId: string } }) => unknown;
    f.client["goat2.boardAction"] = (input: { action: string; input?: { eventId: string } }) => input.action === "ack"
      ? (f.actions.push(input), Effect.succeed({ action: "ack", result: { receipt: receipt(input.input!.eventId) } }))
      : base(input);
    f.events = [{ type: "subscribed", subscription: { boardId: "brd_owner", afterSeq: 0, summary } }];
    f.resolve = false;
    const legacy = await mount();
    expect(legacy.board().canResolve).toBe(false);
    await expect(legacy.board().resolve(["e1"])).resolves.toMatchObject({ ok: false, code: "unavailable" });
    legacy.unmount();

    f.resolve = true;
    const result = await mount();
    expect(result.board().canResolve).toBe(true);
    let answer: unknown;
    await act(async () => { answer = await result.board().resolve(["e1", "e2"]); });
    expect(answer).toEqual({ ok: true });
    expect(f.actions.filter(a => (a as { action: string }).action === "ack")).toEqual([
      { action: "ack", input: { boardId: "brd_owner", eventId: "e1", state: "resolved" } },
      { action: "ack", input: { boardId: "brd_owner", eventId: "e2", state: "resolved" } },
    ]);
    expect(f.apply.mock.calls.map(call => JSON.parse(call[1] as string))).toEqual([
      { type: "receipt", boardId: "brd_owner", receipt: receipt("e1") },
      { type: "receipt", boardId: "brd_owner", receipt: receipt("e2") },
    ]);
    result.unmount();
  });
});
