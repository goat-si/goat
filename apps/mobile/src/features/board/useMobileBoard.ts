import { EnvironmentRegistry, EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { BoardMembership, BoardPlan, BoardReadResult, BoardSubscription, BoardSummary, BoardUpdate, BoardWsAction, BoardWsActionResult } from "@goat2/contracts-rs";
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
import { GOAT2_PHONE_CAPABILITY_BOARD_WS, GOAT2_PHONE_CAPABILITY_BOARD_WS_V2, useGoat2PhoneCapabilities } from "../../state/goat2PhoneCapabilities";

export type MobileBoardState = { readonly status: "off" } | { readonly status: "loading" } | { readonly status: "none" } | { readonly status: "error"; readonly message: string; readonly boardKnown: boolean } | { readonly status: "ready"; readonly patch: BoardPatch };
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
}
export type MobileBoardPeek = { readonly status: "off" | "loading" } | { readonly status: "error"; readonly message: string } | { readonly status: "ready"; readonly summary: BoardSummary | null; readonly plan: BoardPlan | null; readonly members: ReadonlyArray<BoardMembership> };

type BoardEvent = { type: "subscribed"; subscription: BoardSubscription } | { type: "update"; update: BoardUpdate };
type BoardClient = { "goat2.subscribeBoard"?: (input: { boardId: string; v2?: boolean }) => Stream.Stream<BoardEvent, unknown>; "goat2.boardAction"?: (action: BoardWsAction) => Effect.Effect<BoardWsActionResult, unknown> };
type Core = ReturnType<typeof createBoardCoreSession>;

const sessionAtom = (environmentId: EnvironmentId) => connectionAtomRuntime.atom(Stream.unwrap(Effect.gen(function* () {
  const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
  return registry.followStream(environmentId, Stream.unwrap(Effect.gen(function* () {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    return SubscriptionRef.changes(supervisor.session).pipe(Stream.map(session => Option.isSome(session) ? session.value.client as unknown as BoardClient : null));
  })));
})));

function useBoardConnection(environmentId: EnvironmentId, enabled: boolean) {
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
  return { core, client, v2: caps.capabilities.includes(GOAT2_PHONE_CAPABILITY_BOARD_WS_V2), supported: enabled && caps.capabilities.includes(GOAT2_PHONE_CAPABILITY_BOARD_WS) && core !== null };
}

function failure(error: unknown): Extract<MobileBoardWriteResult, { ok: false }> {
  const e = error as { reason?: unknown; code?: unknown; message?: unknown } | null;
  return { ok: false, code: typeof e?.reason === "string" ? e.reason : typeof e?.code === "string" ? e.code : "unavailable", message: typeof e?.message === "string" ? e.message : String(error) };
}
async function action(client: BoardClient | null, input: BoardWsAction): Promise<BoardWsActionResult> {
  if (!client?.["goat2.boardAction"]) throw { code: "unavailable", message: "Board is unavailable." };
  const result = await Effect.runPromise(Effect.match(client["goat2.boardAction"](input), { onFailure: error => ({ ok: false as const, error }), onSuccess: value => ({ ok: true as const, value }) }));
  if (!result.ok) throw result.error;
  return result.value;
}
function expectAction<T extends BoardWsActionResult["action"]>(result: BoardWsActionResult, tag: T): Extract<BoardWsActionResult, { action: T }> {
  if (result.action !== tag) throw new Error(`Unexpected board ${tag} response`);
  return result as Extract<BoardWsActionResult, { action: T }>;
}
// The reads and writes below throw and catch outside the hooks, which React Compiler cannot compile inside try/catch.
/** The newest window of events (following `more` pages up to a cap), the members and the plan of one board. */
async function readBoardSnapshot(client: BoardClient, boardId: string, v2: boolean) {
  const first = expectAction(await action(client, { action: "read", input: { boardId } }), "read").result;
  let read: BoardReadResult = first;
  for (let page = 0; read.more; page++) {
    if (page >= 50) throw new Error("Board snapshot exceeds the page limit.");
    const next = expectAction(await action(client, { action: "read", input: { boardId, afterSeq: read.nextAfterSeq, epoch: read.epoch } }), "read").result;
    if (next.epoch !== first.epoch || next.nextAfterSeq <= read.nextAfterSeq) throw new Error("Board snapshot cursor changed.");
    read = { ...next, retainedFromSeq: first.retainedFromSeq, events: [...read.events, ...next.events] };
  }
  const members = expectAction(await action(client, { action: "members", input: { boardId } }), "members").result;
  const plan = expectAction(await action(client, { action: "plan_read", input: { boardId } }), "plan_read").result;
  const list = v2 ? expectAction(await action(client, { action: "channel", input: { boardId, op: "list", includeArchived: true } }), "channel").result : null;
  return { read, members, plan, channels: list?.channels ?? members.channels ?? [], revision: list?.channelsRevision };
}
async function readBoardPeek(client: BoardClient, boardId: string): Promise<Extract<MobileBoardPeek, { status: "ready" }>> {
  const summary = expectAction(await action(client, { action: "summary", boardId }), "summary").summary ?? null;
  if (!summary) return { status: "ready", summary: null, plan: null, members: [] };
  const plan = expectAction(await action(client, { action: "plan_read", input: { boardId } }), "plan_read").result.plan;
  const members = expectAction(await action(client, { action: "members", input: { boardId } }), "members").result.members;
  return { status: "ready", summary, plan, members };
}
async function runBoardWrite(client: BoardClient | null, value: BoardWsAction): Promise<MobileBoardWriteResult> {
  try {
    await action(client, value);
    return { ok: true };
  } catch (error) {
    return failure(error);
  }
}

// One controller owns the host watch and native scope for all screens showing a board.
const sharedBoards = new Map<string, ReturnType<typeof createSharedBoard>>();
function createSharedBoard(environmentId: EnvironmentId, boardId: string) {
  let state: MobileBoardState = { status: "off" };
  let attempts = 0;
  let boardKnown = false;
  let attached: { core: Core; scope: BoardScope } | null = null;
  let client: BoardClient | null = null;
  let core: Core | null = null;
  let supported = false;
  let v2 = false;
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
      const answer = await action(currentClient, { action: "members", input: { boardId } });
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
      if (update.type === "resync") return restart(update.error.message);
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
      void readBoardSnapshot(currentClient, boardId, v2).then(({ read, members, plan, channels, revision }) => {
        if (!active || restartPending) return;
        scope = { accountGeneration: 0, environmentId: environmentId, machineId: BOARD_LOCAL_MACHINE, boardId, epoch: read.epoch };
        const result = currentCore.attach(scope, JSON.stringify({ read, members, plan, channels, summary: revision === undefined ? summary : { ...summary, channelsRevision: revision } }));
        if (!result.ok) { scope = null; restart(result.rejection.message); return; }
        attached = { core: currentCore, scope };
        loading = false;
        drain();
        for (const update of buffer.splice(0)) apply(update);
        if (!restartPending) attempts = 0;
      }, (error: unknown) => { if (active) restart(failure(error).message); });
    };
    const stream = currentClient["goat2.subscribeBoard"]!({ boardId, ...(v2 ? { v2: true } : {}) }).pipe(Stream.runForEach(event => Effect.sync(() => {
      if (!active || restartPending) return;
      if (event.type === "update") return apply(event.update);
      if (!event.subscription.summary) { missing = true; setState({ status: "none" }); if (buffer.length) restart("Board was created; refreshing."); }
      else void snapshot(event.subscription.summary);
    })), Effect.catch(error => Effect.sync(() => { if (active && !restartPending) { restartPending = true; detach(); setState({ status: "error", message: failure(error).message, boardKnown }); } })));
    const fiber = Effect.runFork(stream);
    cleanup = () => { active = false; if (timer) clearTimeout(timer); detach(); Effect.runFork(Fiber.interrupt(fiber)); };
  };
  const retry = () => { attempts = 0; start(); };
  const write = (value: BoardWsAction): Promise<MobileBoardWriteResult> => supported
    ? runBoardWrite(client, value)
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
  const board = {
    getState: () => state,
    subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    acquire: () => {
      if (refs === 0) {
        sharedBoards.set(JSON.stringify([environmentId, boardId]), board);
        if (supported) start();
      }
      refs++;
      return () => { if (--refs === 0) { cleanup?.(); cleanup = undefined; if (sharedBoards.get(JSON.stringify([environmentId, boardId])) === board) sharedBoards.delete(JSON.stringify([environmentId, boardId])); } };
    },
    configure: (nextCore: Core | null, nextClient: BoardClient | null, nextSupported: boolean, nextV2: boolean) => {
      if (!nextCore) return;
      if (v2 !== nextV2 || supported !== nextSupported || client !== nextClient || (!core && nextCore)) {
        v2 = nextV2; core = nextCore; client = nextClient; supported = nextSupported; attempts = 0; start();
      }
    },
    retry,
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
function getSharedBoard(environmentId: EnvironmentId, boardId: string) {
  const key = JSON.stringify([environmentId, boardId]);
  let board = sharedBoards.get(key);
  if (!board) { board = createSharedBoard(environmentId, boardId); sharedBoards.set(key, board); }
  return board;
}
export function useMobileBoard(input: { readonly environmentId: EnvironmentId; readonly threadId: ThreadId; readonly enabled: boolean }): MobileBoardController {
  const enabled = input.enabled && !input.threadId.startsWith("goat2-remote:");
  const { core, client, supported, v2 } = useBoardConnection(input.environmentId, enabled);
  const boardId = `brd_${input.threadId}`;
  const board = useMemo(() => getSharedBoard(input.environmentId, boardId), [input.environmentId, boardId]);
  const state = useSyncExternalStore(board.subscribe, board.getState, board.getState);
  useEffect(() => board.acquire(), [board]);
  useEffect(() => board.configure(core, client, supported, v2), [board, core, client, supported, v2]);
  return { boardId, state: supported ? state : { status: "off" }, retry: board.retry, markRead: board.markRead, post: board.post, updatePlan: board.updatePlan };
}

export function useMobileBoardPeek(input: { readonly environmentId: EnvironmentId; readonly ownerThreadId: ThreadId; readonly enabled: boolean }): MobileBoardPeek & { readonly retry: () => void; readonly joinThread: (threadId: ThreadId) => Promise<MobileBoardWriteResult> } {
  const { client, supported } = useBoardConnection(input.environmentId, input.enabled && !input.ownerThreadId.startsWith("goat2-remote:"));
  const boardId = `brd_${input.ownerThreadId}`;
  const [state, setState] = useState<MobileBoardPeek>({ status: "off" });
  const [generation, setGeneration] = useState(0);
  const retry = useCallback(() => setGeneration(n => n + 1), []);
  useEffect(() => {
    if (!supported) { setState({ status: "off" }); return; }
    if (!client) { setState({ status: "loading" }); return; }
    let active = true; setState({ status: "loading" });
    void readBoardPeek(client, boardId).then(
      (peek) => { if (active) setState(peek); },
      (error: unknown) => { if (active) setState({ status: "error", message: failure(error).message }); },
    );
    return () => { active = false; };
  }, [supported, client, boardId, generation]);
  const joinThread = async (threadId: ThreadId): Promise<MobileBoardWriteResult> => {
    if (!supported) return { ok: false, code: "unavailable", message: "Board is unavailable." };
    const result = await runBoardWrite(client, { action: "join_thread", boardId, threadId });
    // Read the members again so the new membership shows and Join goes away.
    if (result.ok) retry();
    return result;
  };
  return { ...(supported ? state : { status: "off" as const }), retry, joinThread };
}
