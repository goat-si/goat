// What every consumer of useComputerUseSessions.ts shares for one host client: the active cards and their views, the agent
// cursors, and the background watches that keep both current.
import { isKnownTurnItem } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { changedCardKeys, isPublishedReplacement } from "../host/cardRevisions.ts";
import type { HostClient } from "../host/client.ts";
import type { HostState, ThreadView } from "../host/store.ts";
import { registerIdleReclaimer, type IdleReclaimPass } from "../lib/idleMemoryReclaim.ts";
import { type AgentBrowserSession, useAgentBrowserSessions } from "./agentBrowserSessions.ts";

export const SCREEN_TOOL = /(?:^|__)goat_screen_run$/i;
/** Background transcript watches are disabled (P0-1): avoids holding 8x 1,500-line background streams in renderer heap. */
export const MAX_RUN_WATCHES = 0;
/** Closed transcripts a hidden window keeps, so the threads a person just left open at once. */
const CLOSED_THREADS_KEPT_HIDDEN = 2;

export type Cursor = { readonly threadId: string; readonly targetId: string; readonly label?: string; readonly phase: string; readonly runId: string; readonly needsYou?: boolean };
export const NO_CURSORS: readonly Cursor[] = [];

export type HostSnapshotLike = { readonly state: HostState; readonly computerUseState?: { readonly emergencyStopped?: boolean } | undefined };

export type Card = HostState["cards"][string];
export type SessionState = Pick<HostState, "cards" | "threads">;

/**
 * Active cards of every machine. A thread on another machine counts too: its machine captures the live picture and this
 * host relays it (subscribe_preview_frames with machine, host status remotePreview), so a remote screen.app() gets a
 * card like a local one. Its views and preview cards use the store key (threadKey), which names the machine.
 */
function eligible(card: Card | undefined): card is Card {
  return !!card?.activeRunId && card.archivedAt === null && !card.fenced;
}

interface ActiveProjection {
  readonly cards: readonly Card[];
  readonly state: SessionState;
  readonly ids: string;
  readonly runs: string;
  /** Local threads with a screen call running, whatever it targets. */
  readonly controlling: string;
}

export const NO_ACTIVE: ActiveProjection = { cards: [], state: { cards: {}, threads: {} }, ids: "", runs: "", controlling: "" };

/** The host keeps this view current, so what it says about running calls holds now. */
export function isLiveThreadView(view: ThreadView | undefined): boolean {
  return view !== undefined && view.subId !== null && view.caughtUp && !view.subscriptionError;
}

/**
 * A mounted session consumer indexes card keys in store order. Its results hold active cards (local and remote) and
 * their views; `ids` lists only local ones, the threads this hook subscribes itself (a remote card shows once its view
 * is loaded by the thread that shows it).
 * PERF-P0-05: a result changes only with what its readers use from a card (id, title, run, archive, fence, machine)
 * or with the parts of a view they use (its lines, running items and checkpoint fold), so a running thread's routine
 * frame (updatedAt, seqs, latest answer, context usage) or its streamed text keeps the result, its cards and its views as
 * they were when it was made: a reader of state.threads here must not read a view's streaming text.
 * isStale names a view that no longer follows its running thread: it is left out.
 */
export function createActiveProjection(isStale: (key: string, view: ThreadView) => boolean = () => false) {
  let lastSnapshot: WeakRef<HostSnapshotLike> | undefined;
  let lastCards: HostState["cards"] | undefined;
  let inputs: unknown[] = [];
  let result = NO_ACTIVE;
  const localOrder = new Map<string, number>();
  const activeOrder = new Map<string, number>();
  let keys: string[] = [];

  function rebuild(cards: HostState["cards"]) {
    localOrder.clear();
    activeOrder.clear();
    for (const key of Object.keys(cards)) {
      const card = cards[key];
      if (!card) continue;
      const order = localOrder.size;
      localOrder.set(key, order);
      if (eligible(card)) activeOrder.set(key, order);
    }
    keys = [...activeOrder.keys()];
  }

  function replace(cards: HostState["cards"], changes: readonly string[]) {
    let membershipChanged = false;
    for (const key of changes) {
      const card = cards[key];
      const order = localOrder.get(key);
      if (!card || order === undefined) {
        rebuild(cards);
        return;
      }
      if (eligible(card)) {
        if (!activeOrder.has(key) && order !== undefined) {
          activeOrder.set(key, order);
          membershipChanged = true;
        }
      } else if (activeOrder.delete(key)) {
        membershipChanged = true;
      }
    }
    if (membershipChanged) keys = [...activeOrder].sort((a, b) => a[1] - b[1]).map(([key]) => key);
  }

  return (snapshot: HostSnapshotLike): ActiveProjection => {
    if (lastSnapshot?.deref() === snapshot) return result;
    const cards = snapshot.state.cards;
    if (cards !== lastCards) {
      const changes = lastCards && changedCardKeys(lastCards, cards);
      if (changes) replace(cards, changes);
      else rebuild(cards);
    } else if (!isPublishedReplacement(cards)) {
      // Standalone stores may mutate an unversioned map when publishing a new snapshot.
      rebuild(cards);
    }
    lastCards = cards;
    lastSnapshot = new WeakRef(snapshot);

    const viewOf = (key: string) => {
      const view = snapshot.state.threads[key];
      return view !== undefined && isStale(key, view) ? undefined : view;
    };
    const nextInputs: unknown[] = [];
    for (const key of keys) {
      const card = cards[key];
      if (!card) continue;
      const view = viewOf(key);
      nextInputs.push(key, card.id, card.activeRunId, card.title, card.archivedAt, card.fenced ?? null, card.machine ?? null, view !== undefined, view?.running, view?.lines, view?.checkpointFold);
    }
    if (inputs.length === nextInputs.length && nextInputs.every((value, i) => value === inputs[i])) return result;
    inputs = nextInputs;
    const active: Card[] = [];
    const state: SessionState = { cards: {}, threads: {} };
    for (const key of keys) {
      const card = cards[key];
      if (!card) continue;
      active.push(card);
      state.cards[key] = card;
      const view = viewOf(key);
      if (view) state.threads[key] = view;
    }
    const local = active.filter((card) => !card.machine);
    result = {
      cards: active, state,
      ids: local.map((card) => card.id).sort().join("\0"),
      runs: active.map((card) => JSON.stringify([card.id, card.activeRunId])).sort().join("\0"),
      controlling: local.filter((card) => hasRunningScreenCall(state.threads[card.id])).map((card) => card.id).sort().join("\0"),
    };
    return result;
  };
}

const hasRunningScreenCall = (view: ThreadView | undefined): boolean =>
  view !== undefined && Object.values(view.running).some((item) =>
    isKnownTurnItem(item) && item.type === "dynamic_tool" && Boolean(item.toolName) && SCREEN_TOOL.test(item.toolName ?? ""));

/** This machine's threads with a live built-in browser tab. */
export function browserThreadIds(sessions: Readonly<Record<string, AgentBrowserSession>>): string {
  const ids = new Set<string>();
  for (const session of Object.values(sessions)) if (session.environmentId === GOAT2_ENVIRONMENT_ID) ids.add(session.threadId);
  return [...ids].sort().join("\0");
}

interface ActiveProjectionController {
  /**
   * A local thread runs that nobody watches, or whose watch has not caught up yet: whether it controls a screen is unknown. The host
   * sends a thread's cursor and calls only to its subscribers, so with no background watches this holds for every run not on screen.
   */
  readonly hasUnwatchedRun: (snapshot: HostSnapshotLike) => boolean;
  readonly project: (snapshot: HostSnapshotLike) => ActiveProjection;
  readonly getCursors: () => readonly Cursor[];
  /** A subscribed consumer counts as mounted: the first one starts the controller, the last one stops it. */
  readonly subscribeCursors: (listener: () => void) => () => void;
  /** Drops the cursors of ended runs and watches the running threads that matter most. */
  readonly sync: () => void;
}

/**
 * What every consumer of a host client shares: one index of its cards, the agent cursors and the background watches. Up to
 * five consumers are mounted at once, and each used to keep all three.
 */
function createActiveProjectionController(client: HostClient): ActiveProjectionController {
  const held = new Map<string, () => void>();
  // Running threads past the limit. A view one of them left behind keeps the items that ran then, for good.
  let unwatched: ReadonlySet<string> = new Set();
  const isStale = (key: string, view: ThreadView) => unwatched.has(key) && view.subId === null;
  // Threads that were past the limit and may not have reported since. One gets a watch when another run ends, and what it did
  // unwatched is known only once that watch has caught up.
  let unreported: ReadonlySet<string> = new Set();
  const listeners = new Set<() => void>();
  let projection = createActiveProjection(isStale);
  let cursors = NO_CURSORS;
  let holders = 0;
  let stops: Array<() => void> = [];
  let syncing = false;

  const setCursors = (next: readonly Cursor[]) => {
    if (next.length === 0 && cursors.length === 0) return;
    cursors = next;
    for (const listener of [...listeners]) listener();
  };
  const runOf = (threadId: string) => client.getSnapshot().state.cards[threadId]?.activeRunId;

  /** The running local threads, the ones to watch first. */
  const byImportance = (): readonly string[] => {
    const snapshot = client.getSnapshot();
    const active = projection(snapshot);
    const local = active.cards.filter((card) => !card.machine);
    if (local.length <= MAX_RUN_WATCHES) return local.map((card) => card.id);
    const controlling = new Set([...active.controlling.split("\0"), ...cursors.map((cursor) => cursor.threadId)]);
    const browsing = new Set(browserThreadIds(useAgentBrowserSessions.getState().sessions).split("\0"));
    // A watched thread keeps its place while it runs: following the newest ones would swap subscriptions with every update,
    // each a new transcript replay. The thread on screen is watched by its own timeline.
    const first = (a: string, b: string, has: (id: string) => boolean) => Number(has(b)) - Number(has(a));
    // The projection keeps a card while only its times change.
    const updatedAt = (id: string) => snapshot.state.cards[id]?.updatedAt ?? "";
    return local.sort((a, b) =>
      first(a.id, b.id, (id) => controlling.has(id)) ||
      first(a.id, b.id, (id) => browsing.has(id)) ||
      first(a.id, b.id, (id) => held.has(id)) ||
      first(a.id, b.id, (id) => isLiveThreadView(snapshot.state.threads[id])) ||
      updatedAt(b.id).localeCompare(updatedAt(a.id)) || a.id.localeCompare(b.id),
    ).map((card) => card.id);
  };

  const sync = () => {
    // Watching and releasing publish host state, which can lead back here.
    if (syncing || holders === 0) return;
    syncing = true;
    try {
      const kept = cursors.filter((cursor) => runOf(cursor.threadId) === cursor.runId);
      if (kept.length !== cursors.length) setCursors(kept);
      const running = byImportance();
      const wanted = MAX_RUN_WATCHES > 0 ? new Set(running.slice(0, MAX_RUN_WATCHES)) : new Set<string>();
      const { threads } = client.getSnapshot().state;
      unreported = new Set(running.filter((id, i) => i >= MAX_RUN_WATCHES || (unreported.has(id) && !isLiveThreadView(threads[id]))));
      unwatched = new Set(running.slice(MAX_RUN_WATCHES));
      for (const [id, stop] of held) {
        if (wanted.has(id)) continue;
        held.delete(id);
        stop();
      }
      for (const id of wanted) if (!held.has(id)) held.set(id, client.watchThread(id));
    } finally {
      syncing = false;
    }
  };

  const onCursor: Parameters<HostClient["subscribeAgentCursor"]>[0] = ({ threadId, snapshot: cursor }) => {
    const { targetId, runId } = cursor.identity;
    const kept = cursors.filter((entry) => runOf(entry.threadId) === entry.runId && (entry.threadId !== threadId || entry.targetId !== targetId));
    if (cursor.phase === "hidden" || cursor.phase === "resting" || runOf(threadId) !== runId) setCursors(kept);
    else setCursors([...kept, { threadId, targetId, phase: cursor.phase, runId, ...(cursor.label ? { label: cursor.label } : {}), ...(cursor.needsYou ? { needsYou: true } : {}) }]);
  };
  const onCursorReset = (threadId: string | null) => setCursors(threadId === null ? NO_CURSORS : cursors.filter((entry) => entry.threadId !== threadId));
  const reclaim = ({ reason }: IdleReclaimPass) => {
    if (reason === "memory-watchdog") client.evictClosedThreads(0);
    else if (reason === "window-hidden" || document.visibilityState === "hidden") client.evictClosedThreads(CLOSED_THREADS_KEPT_HIDDEN);
  };

  const retain = () => {
    if (holders++ === 0) stops = [client.subscribeAgentCursor(onCursor), client.subscribeAgentCursorReset(onCursorReset), registerIdleReclaimer(reclaim)];
    let done = false;
    return () => {
      if (done) return;
      done = true;
      if (--holders > 0) return;
      for (const stop of [...stops, ...held.values()]) stop();
      stops = [];
      held.clear();
      unwatched = new Set();
      unreported = new Set();
      cursors = NO_CURSORS;
      // The last result holds the running threads' lines.
      projection = createActiveProjection(isStale);
    };
  };

  return {
    hasUnwatchedRun: (snapshot) => {
      const local = projection(snapshot).cards.filter((card) => !card.machine);
      return local.some(({ id }) => (local.length > MAX_RUN_WATCHES || unreported.has(id)) && !isLiveThreadView(snapshot.state.threads[id]));
    },
    project: (snapshot) => projection(snapshot),
    getCursors: () => cursors,
    subscribeCursors: (listener) => {
      listeners.add(listener);
      const release = retain();
      return () => {
        listeners.delete(listener);
        release();
      };
    },
    sync,
  };
}

const controllers = new WeakMap<HostClient, ActiveProjectionController>();
export function activeProjectionControllerOf(client: HostClient): ActiveProjectionController {
  let controller = controllers.get(client);
  if (controller === undefined) {
    controller = createActiveProjectionController(client);
    controllers.set(client, controller);
  }
  return controller;
}
