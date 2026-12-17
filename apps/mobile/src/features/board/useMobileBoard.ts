import { EnvironmentRegistry, EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { decodeRemoteMachineThreadId, REMOTE_MACHINE_ID_PREFIX } from "@goat2/client";
import type { MachineRef, BoardDeliveryReceipt, BoardMembership, BoardPlan, BoardReadResult, BoardSubscription, BoardSummary, BoardUpdate, BoardWsAction, BoardWsActionResult } from "@goat2/contracts-rs";
import * as Crypto from "expo-crypto";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { AsyncResult } from "effect/reactivity";
import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { BOARD_LOCAL_MACHINE, createBoardCoreSession, resolveBoardCoreNative, type BoardPatch, type BoardScope } from "../../connection/board-core";
import { connectionAtomRuntime } from "../../connection/runtime";
import { appAtomRegistry } from "../../state/atom-registry";
import { GOAT2_PHONE_CAPABILITY_BOARD_RESOLVE, GOAT2_PHONE_CAPABILITY_BOARD_WS, GOAT2_PHONE_CAPABILITY_BOARD_WS_V2, useGoat2PhoneCapabilities } from "../../state/goat2PhoneCapabilities";

export type MobileBoardState = { readonly status: "off" } | { readonly status: "loading" } | { readonly status: "none" } | { readonly status: "error"; readonly message: string; readonly boardKnown: boolean; readonly code?: string } | { readonly status: "ready"; readonly patch: BoardPatch };
export type MobileBoardWriteResult = { readonly ok: true } | { readonly ok: false; readonly code: string; readonly message: string };
export interface MobileBoardController {
  /** The board this thread owns (`brd_<threadId>`), the one the controller reads and writes. */
  readonly boardId: string;
  readonly state: MobileBoardState;
  readonly retry: () => void;
  readonly markRead: (seq: number) => void;
  /** Explicit ids belong to the caller. Otherwise the board retains an id per recipient list until success or edit. */
  readonly post: (input: { readonly kind: "instruction" | "answer"; readonly text: string; readonly to?: ReadonlyArray<string>; readonly replyTo?: string; readonly urgent?: boolean; readonly channel?: string; readonly outcomeId?: string; readonly clientRequestId?: string }) => Promise<MobileBoardWriteResult>;
  readonly updatePlan: (input: { readonly expectedRevision: number; readonly goal?: { readonly title: string; readonly line: string }; readonly outcomes: ReadonlyArray<{ readonly id: string; readonly text: string; readonly channel?: string; readonly members?: readonly string[] }> }) => Promise<MobileBoardWriteResult>;
  /** The host lets the person resolve Needs-you items (capability board_resolve/1). */
  readonly canResolve: boolean;
  /** Resolves each event for the person (`ack` with `resolved`), one at a time; stops at the first refusal. */
  readonly resolve: (eventIds: ReadonlyArray<string>) => Promise<MobileBoardWriteResult>;
}
export type MobileBoardPeek = { readonly status: "off" | "loading" } | { readonly status: "error"; readonly message: string } | { readonly status: "ready"; readonly summary: BoardSummary | null; readonly plan: BoardPlan | null; readonly members: ReadonlyArray<BoardMembership> };

type BoardEvent = { type: "subscribed"; subscription: BoardSubscription } | { type: "update"; update: BoardUpdate };
type BoardClient = {
  "goat2.remoteBoard"?: () => Stream.Stream<boolean>;
  "goat2.subscribeBoard"?: (input: { boardId: string; machine?: MachineRef; v2?: boolean }) => Stream.Stream<BoardEvent, unknown>;
  "goat2.boardAction"?: (action: BoardWsAction | { machine: MachineRef; action: BoardWsAction }) => Effect.Effect<BoardWsActionResult, unknown>;
};
type BoardTarget = { client: BoardClient; machine?: MachineRef };
function targetFor(client: BoardClient | null, nodeId?: string): BoardTarget | null {
  return client && { client, ...(nodeId && { machine: { nodeId, name: nodeId } }) };
}
type Core = ReturnType<typeof createBoardCoreSession>;

const sessionAtom = (environmentId: EnvironmentId) => connectionAtomRuntime.atom(Stream.unwrap(Effect.gen(function* () {
  const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
  return registry.followStream(environmentId, Stream.unwrap(Effect.gen(function* () {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    return SubscriptionRef.changes(supervisor.session).pipe(Stream.map(session => Option.isSome(session) ? session.value.client as unknown as BoardClient : null));
  })));
})));

function useBoardConnection(environmentId: EnvironmentId, owner: ThreadId, requested: boolean) {
  const remote = decodeRemoteMachineThreadId(owner);
  const nodeId = remote?.nodeId;
  const boardId = `brd_${remote?.threadId ?? owner}`;
  const enabled = requested && (remote !== null || !owner.startsWith(REMOTE_MACHINE_ID_PREFIX));
  const caps = useGoat2PhoneCapabilities(environmentId, enabled);
  const [core, setCore] = useState<Core | null>(null);
  const [client, setClient] = useState<BoardClient | null>(null);
  const atom = useMemo(() => sessionAtom(environmentId), [environmentId]);
  useEffect(() => {
    let active = true;
    if (enabled) void resolveBoardCoreNative().then(native => { if (active) setCore(native ? createBoardCoreSession(native) : null); });
    else setCore(null);
    return () => { active = false; };
  }, [enabled]);
  useEffect(() => {
    if (!enabled) return;
    const apply = (result: AsyncResult.AsyncResult<BoardClient | null, unknown>) => setClient(AsyncResult.isSuccess(result) ? result.value : null);
    apply(appAtomRegistry.get(atom));
    return appAtomRegistry.subscribe(atom, apply);
  }, [atom, enabled]);
  const [forwarding, setForwarding] = useState<BoardClient | null>(null);
  useEffect(() => {
    if (!enabled || !nodeId || !client?.["goat2.remoteBoard"]) return;
    const fiber = Effect.runFork(client["goat2.remoteBoard"]().pipe(
      Stream.runForEach(on => Effect.sync(() => setForwarding(on ? client : null))),
    ));
    return () => { Effect.runFork(Fiber.interrupt(fiber)); };
  }, [client, enabled, nodeId]);
  const supported = enabled && caps.capabilities.includes(GOAT2_PHONE_CAPABILITY_BOARD_WS) && core !== null
    && (!nodeId || (client !== null && forwarding === client));
  return {
    core, client, supported, boardId, nodeId,
    v2: caps.capabilities.includes(GOAT2_PHONE_CAPABILITY_BOARD_WS_V2),
    resolvable: caps.capabilities.includes(GOAT2_PHONE_CAPABILITY_BOARD_RESOLVE),
  };
}

function failure(error: unknown): Extract<MobileBoardWriteResult, { ok: false }> {
  const e = error as { reason?: unknown; code?: unknown; message?: unknown } | null;
  return { ok: false, code: typeof e?.reason === "string" ? e.reason : typeof e?.code === "string" ? e.code : "unavailable", message: typeof e?.message === "string" ? e.message : String(error) };
}
async function action(target: BoardTarget | null, input: BoardWsAction): Promise<BoardWsActionResult> {
  if (!target?.client["goat2.boardAction"]) throw { code: "unavailable", message: "Board is unavailable." };
  const result = await Effect.runPromise(Effect.match(target.client["goat2.boardAction"](target.machine ? { machine: target.machine, action: input } : input), { onFailure: error => ({ ok: false as const, error }), onSuccess: value => ({ ok: true as const, value }) }));
  if (!result.ok) throw result.error;
  return result.value;
}
function expectAction<T extends BoardWsActionResult["action"]>(result: BoardWsActionResult, tag: T): Extract<BoardWsActionResult, { action: T }> {
  if (result.action !== tag) throw new Error(`Unexpected board ${tag} response`);
  return result as Extract<BoardWsActionResult, { action: T }>;
}
// The reads and writes below throw and catch outside the hooks, which React Compiler cannot compile inside try/catch.
/**
 * The newest window of events (following `more` pages up to a cap), the members (those who left too, so their posts
 * keep a name), the plan of one board, and the resolutions the pages carry (fed to the projector as receipts).
 */
async function readBoardSnapshot(client: BoardTarget, boardId: string, v2: boolean) {
  const first = expectAction(await action(client, { action: "read", input: { boardId } }), "read").result;
  let read: BoardReadResult = first;
  const receipts = [...(first.resolvedReceipts ?? [])];
  for (let page = 0; read.more; page++) {
    if (page >= 50) throw new Error("Board snapshot exceeds the page limit.");
    const next = expectAction(await action(client, { action: "read", input: { boardId, afterSeq: read.nextAfterSeq, epoch: read.epoch } }), "read").result;
    if (next.epoch !== first.epoch || next.nextAfterSeq <= read.nextAfterSeq) throw new Error("Board snapshot cursor changed.");
    receipts.push(...(next.resolvedReceipts ?? []));
    read = { ...next, retainedFromSeq: first.retainedFromSeq, events: [...read.events, ...next.events] };
  }
  const { resolvedReceipts: _carried, ...events } = read;
  const members = expectAction(await action(client, { action: "members", input: { boardId, includeInactive: true } }), "members").result;
  const plan = expectAction(await action(client, { action: "plan_read", input: { boardId } }), "plan_read").result;
  const list = v2 ? await action(client, { action: "channel", input: { boardId, op: "list", includeArchived: true } })
    .then(result => expectAction(result, "channel").result, () => null) : null;
  return { read: events, receipts, members, plan, channels: list?.channels ?? members.channels ?? [], revision: list?.channelsRevision };
}
async function readBoardPeek(client: BoardTarget, boardId: string): Promise<Extract<MobileBoardPeek, { status: "ready" }>> {
  const summary = expectAction(await action(client, { action: "summary", boardId }), "summary").summary ?? null;
  if (!summary) return { status: "ready", summary: null, plan: null, members: [] };
  const plan = expectAction(await action(client, { action: "plan_read", input: { boardId } }), "plan_read").result.plan;
  const members = expectAction(await action(client, { action: "members", input: { boardId } }), "members").result.members;
  return { status: "ready", summary, plan, members };
}
async function runBoardWrite(client: BoardTarget | null, value: BoardWsAction): Promise<MobileBoardWriteResult> {
  try {
    await action(client, value);
    return { ok: true };
  } catch (error) {
    return failure(error);
  }
}
/** The person resolves one event; the answer carries the receipt to apply. */
async function resolveOne(client: BoardTarget | null, boardId: string, eventId: string): Promise<{ readonly ok: true; readonly receipt: BoardDeliveryReceipt } | Extract<MobileBoardWriteResult, { ok: false }>> {
  try {
    const answer = expectAction(await action(client, { action: "ack", input: { boardId, eventId, state: "resolved" } }), "ack");
    return { ok: true, receipt: answer.result.receipt };
  } catch (error) {
    return failure(error);
  }
}

// One controller owns the host watch and native scope for all screens showing a board.
const sharedBoards = new Map<string, ReturnType<typeof createSharedBoard>>();
function createSharedBoard(key: string, environmentId: EnvironmentId, boardId: string, nodeId?: string) {
  let state: MobileBoardState = { status: "off" };
  let attempts = 0;
  let boardKnown = false;
  let attached: { core: Core; scope: BoardScope } | null = null;
  let client: BoardClient | null = null;
  let core: Core | null = null;
  let supported = false;
  let v2 = false;
  let resolvable = false;
  /** Applies a host update to the attached scope while a watch runs (the person's own resolve answers). */
  let liveApply: ((update: BoardUpdate) => void) | null = null;
  let cleanup: (() => void) | undefined;
  let refs = 0;
  const listeners = new Set<() => void>();
  const attemptsByRecipient = new Map<string, { payload: string; id: string }>();
  let postEpoch: string | undefined;
  const setState = (next: MobileBoardState) => {
    if (next.status === "ready" && postEpoch !== next.patch.summary.epoch) {
      if (postEpoch !== undefined) attemptsByRecipient.clear();
      postEpoch = next.patch.summary.epoch;
    }
    state = next;
    for (const listener of listeners) listener();
  };
  const start = () => {
    cleanup?.(); cleanup = undefined;
    if (!supported || !core) { setState({ status: "off" }); return; }
    if (!client?.["goat2.subscribeBoard"] || !client["goat2.boardAction"]) { setState({ status: "loading" }); return; }
    const currentCore = core;
    const currentClient = client;
    const target = targetFor(currentClient, nodeId)!;
    let active = true;
    let scope: BoardScope | null = null;
    let loading = false;
    let missing = false;
    let restartPending = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const buffer: BoardUpdate[] = [];
    setState({ status: "loading" });
    const detach = () => { if (scope) { currentCore.detach(scope); if (attached?.scope === scope) attached = null; scope = null; } };
    const restart = (message: string) => {
      if (!active || restartPending) return;
      restartPending = true; detach();
      if (++attempts > 3) { setState({ status: "error", message, boardKnown }); return; }
      setState({ status: "loading" });
      timer = setTimeout(() => { if (active) start(); }, 250 * attempts);
    };
    const remoteFailure = (error: unknown) => {
      const { code, message } = failure(error);
      if (!nodeId || (code !== "not_available" && code !== "remote_outdated")) return false;
      restartPending = true;
      detach();
      setState({ status: "error", message, code, boardKnown });
      return true;
    };
    const drain = () => {
      if (!scope) return;
      const result = currentCore.drain(scope, 0);
      if (!result.ok) return restart(result.rejection.message);
      if (!result.value || !result.value.full) return restart("Native board did not return a full patch.");
      setState({ status: "ready", patch: result.value });
    };
    let refreshId = 0;
    let refreshing = false;
    const refreshMembers = async (): Promise<void> => {
      const id = ++refreshId;
      if (refreshing) return;
      refreshing = true;
      const answer = await action(target, { action: "members", input: { boardId } });
      refreshing = false;
      if (!active || restartPending || !scope) return;
      if (id !== refreshId) return refreshMembers();
      let changed = false;
      for (const membership of expectAction(answer, "members").result.members) {
        const result = currentCore.apply(scope, JSON.stringify({ type: "member", membership }));
        if (!result.ok) return restart(result.rejection.message);
        changed ||= result.value.applied;
      }
      if (changed) drain();
    };
    const apply = (update: BoardUpdate) => {
      if (restartPending) return;
      if (update.type === "resync") { if (!remoteFailure(update.error)) restart(update.error.message); return; }
      if (!scope || loading) { buffer.push(update); if (missing) restart("Board was created; refreshing."); return; }
      const result = currentCore.apply(scope, JSON.stringify(update));
      if (!result.ok) return restart(result.rejection.message);
      if (result.value.applied) {
        drain();
        if (v2 && (update.type === "channels" || update.type === "event" || update.type === "member")) {
          void refreshMembers().catch(error => { if (active) restart(failure(error).message); });
        }
      }
    };
    const snapshot = (summary: BoardSummary) => {
      boardKnown = true;
      loading = true;
      void readBoardSnapshot(target, boardId, v2).then(({ read, receipts, members, plan, channels, revision }) => {
        if (!active || restartPending) return;
        scope = { accountGeneration: 0, environmentId: environmentId, machineId: nodeId ?? BOARD_LOCAL_MACHINE, boardId, epoch: read.epoch };
        const result = currentCore.attach(scope, JSON.stringify({ read, members, plan, channels, receipts, summary: revision === undefined ? summary : { ...summary, channelsRevision: revision } }));
        if (!result.ok) { scope = null; restart(result.rejection.message); return; }
        attached = { core: currentCore, scope };
        loading = false;
        drain();
        for (const update of buffer.splice(0)) apply(update);
        if (!restartPending) attempts = 0;
      }, (error: unknown) => { if (active && !restartPending && !remoteFailure(error)) restart(failure(error).message); });
    };
    const stream = currentClient["goat2.subscribeBoard"]!({ boardId, ...(target.machine && { machine: target.machine }), ...(v2 ? { v2: true } : {}) }).pipe(Stream.runForEach(event => Effect.sync(() => {
      if (!active || restartPending) return;
      if (event.type === "update") return apply(event.update);
      if (!event.subscription.summary) { missing = true; setState({ status: "none" }); if (buffer.length) restart("Board was created; refreshing."); }
      else void snapshot(event.subscription.summary);
    })), Effect.catch(error => Effect.sync(() => {
      if (!active || restartPending) return;
      restartPending = true;
      detach();
      const { code, message } = failure(error);
      setState({ status: "error", message, code, boardKnown });
    })));
    const fiber = Effect.runFork(stream);
    liveApply = apply;
    cleanup = () => { active = false; if (liveApply === apply) liveApply = null; if (timer) clearTimeout(timer); detach(); Effect.runFork(Fiber.interrupt(fiber)); };
  };
  const retry = () => { attempts = 0; start(); };
  const write = (value: BoardWsAction): Promise<MobileBoardWriteResult> => supported
    ? runBoardWrite(targetFor(client, nodeId), value)
    : Promise.resolve({ ok: false, code: "unavailable", message: "Board is unavailable." });
  const post: MobileBoardController["post"] = async ({ to, clientRequestId, ...value }) => {
    const input = { ...value, ...(to ? { to: [...to] } : {}), boardId };
    if (clientRequestId !== undefined) return write({ action: "post", input: { ...input, clientRequestId } });

    const recipient = JSON.stringify(to ?? []);
    const payload = JSON.stringify([value.kind, value.text, value.replyTo, value.urgent, value.channel, value.outcomeId]);
    const previous = attemptsByRecipient.get(recipient);
    const attempt = previous?.payload === payload ? previous : { payload, id: Crypto.randomUUID() };
    attemptsByRecipient.set(recipient, attempt);
    const result = await write({ action: "post", input: { ...input, clientRequestId: attempt.id } });
    // A delayed acknowledgement must not retire a newer message to the same recipient.
    if (result.ok && attemptsByRecipient.get(recipient) === attempt) attemptsByRecipient.delete(recipient);
    return result;
  };
  const resolve: MobileBoardController["resolve"] = async (eventIds) => {
    if (!supported || !resolvable) return { ok: false, code: "unavailable", message: "Board is unavailable." };
    for (const eventId of eventIds) {
      const result = await resolveOne(targetFor(client, nodeId), boardId, eventId);
      if (!result.ok) return result;
      liveApply?.({ type: "receipt", boardId, receipt: result.receipt });
    }
    return { ok: true };
  };
  const board = {
    getState: () => state,
    subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    acquire: () => {
      if (refs === 0) {
        sharedBoards.set(key, board);
        if (supported) start();
      }
      refs++;
      return () => { if (--refs === 0) { cleanup?.(); cleanup = undefined; if (sharedBoards.get(key) === board) sharedBoards.delete(key); } };
    },
    configure: (nextCore: Core | null, nextClient: BoardClient | null, nextSupported: boolean, nextV2: boolean, nextResolvable: boolean) => {
      resolvable = nextResolvable;
      if (!nextCore) return;
      if (v2 !== nextV2 || supported !== nextSupported || client !== nextClient || (!core && nextCore)) {
        v2 = nextV2; core = nextCore; client = nextClient; supported = nextSupported; attempts = 0; start();
      }
    },
    retry,
    resolve,
    markRead: (seq: number) => { const current = attached; if (!current) return; const result = current.core.markRead(current.scope, seq); if (!result.ok) { retry(); return; } if (result.value) { const patch = current.core.drain(current.scope, 0); if (patch.ok && patch.value?.full) setState({ status: "ready", patch: patch.value }); else retry(); } },
    post,
    updatePlan: (value: Parameters<MobileBoardController["updatePlan"]>[0]) => write({ action: "plan_update", input: { ...value, outcomes: value.outcomes.map(item => {
      const previous = state.status === "ready" ? state.patch.outcomes.find(row => row.id === item.id) : undefined;
      const channel = item.channel ?? previous?.channel;
      const members = item.members ?? previous?.members;
      return { id: item.id, text: item.text, ...(channel ? { channel } : {}), ...(members?.length ? { members: [...members] } : {}) };
    }), boardId } }),
  };
  return board;
}
function getSharedBoard(environmentId: EnvironmentId, boardId: string, nodeId?: string) {
  const key = JSON.stringify([environmentId, nodeId, boardId]);
  let board = sharedBoards.get(key);
  if (!board) { board = createSharedBoard(key, environmentId, boardId, nodeId); sharedBoards.set(key, board); }
  return board;
}
export function useMobileBoard(input: { readonly environmentId: EnvironmentId; readonly threadId: ThreadId; readonly enabled: boolean }): MobileBoardController {
  const { core, client, v2, resolvable, supported, boardId, nodeId } = useBoardConnection(input.environmentId, input.threadId, input.enabled);
  const board = useMemo(() => getSharedBoard(input.environmentId, boardId, nodeId), [input.environmentId, boardId, nodeId]);
  const state = useSyncExternalStore(board.subscribe, board.getState, board.getState);
  useEffect(() => board.acquire(), [board]);
  useEffect(() => board.configure(core, client, supported, v2, resolvable), [board, core, client, supported, v2, resolvable]);
  return { boardId, state: supported ? state : { status: "off" }, retry: board.retry, markRead: board.markRead, post: board.post, updatePlan: board.updatePlan, canResolve: supported && resolvable, resolve: board.resolve };
}

export function useMobileBoardPeek(input: { readonly environmentId: EnvironmentId; readonly ownerThreadId: ThreadId; readonly enabled: boolean }): MobileBoardPeek & { readonly retry: () => void; readonly joinThread: (threadId: ThreadId) => Promise<MobileBoardWriteResult> } {
  const { client, supported, boardId, nodeId } = useBoardConnection(input.environmentId, input.ownerThreadId, input.enabled);
  const [state, setState] = useState<MobileBoardPeek>({ status: "off" });
  const [generation, setGeneration] = useState(0);
  const retry = useCallback(() => setGeneration(n => n + 1), []);
  useEffect(() => {
    if (!supported) { setState({ status: "off" }); return; }
    if (!client) { setState({ status: "loading" }); return; }
    let active = true; setState({ status: "loading" });
    void readBoardPeek(targetFor(client, nodeId)!, boardId).then(
      (peek) => { if (active) setState(peek); },
      (error: unknown) => { if (active) setState({ status: "error", message: failure(error).message }); },
    );
    return () => { active = false; };
  }, [supported, client, boardId, nodeId, generation]);
  const joinThread = async (threadId: ThreadId): Promise<MobileBoardWriteResult> => {
    if (!supported) return { ok: false, code: "unavailable", message: "Board is unavailable." };
    const remote = decodeRemoteMachineThreadId(threadId);
    if (remote?.nodeId !== nodeId || (!remote && threadId.startsWith(REMOTE_MACHINE_ID_PREFIX))) {
      return { ok: false, code: "conflicting_machine", message: "The thread and board must be on the same machine." };
    }
    const result = await runBoardWrite(targetFor(client, nodeId), { action: "join_thread", boardId, threadId: remote?.threadId ?? threadId });
    // Read the members again so the new membership shows and Join goes away.
    if (result.ok) retry();
    return result;
  };
  return { ...(supported ? state : { status: "off" as const }), retry, joinThread };
}
