import { isKnownTurnItem } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { changedCardKeys, isPublishedReplacement } from "@goat2/client/card-sync";
import type { HostClient } from "../host/client.ts";
import type { HostState, ThreadView } from "../host/store.ts";
import { registerIdleReclaimer, type IdleReclaimPass } from "../lib/idleMemoryReclaim.ts";
import { type AgentBrowserSession, useAgentBrowserSessions } from "./agentBrowserSessions.ts";
import { extensionTabId } from "./extensionTabs.ts";

export const SCREEN_TOOL = /(?:^|__)goat_screen_run$/i;
/** Background transcript watches are disabled (P0-1): avoids holding 8x 1,500-line background streams in renderer heap. */
export const MAX_RUN_WATCHES = 0;
/** Closed transcripts a hidden window keeps, so the threads a person just left open at once. */
const CLOSED_THREADS_KEPT_HIDDEN = 2;

export type Cursor = { readonly threadId: string; readonly targetId: string; readonly label?: string; readonly phase: string; readonly runId: string; readonly needsYou?: boolean; /** The transcript position an extension tab opened at; 0 unless this window saw it open beside another one. */ readonly since?: number };
export const NO_CURSORS: readonly Cursor[] = [];

export type HostSnapshotLike = { readonly state: HostState; readonly computerUseState?: { readonly emergencyStopped?: boolean } | undefined };

export type Card = HostState["cards"][string];
export type SessionState = Pick<HostState, "cards" | "threads">;

/** Remote hosts capture frames and relay them via subscribe_preview_frames when remotePreview is available.
 * Use machine-scoped thread keys for both views and cards. */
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

// Subscribe only to local IDs and use remote views loaded elsewhere, excluding stale views. Routine updates and
// streamed text reuse the projection, so readers can rely only on indexed card fields, lines, running items and
// checkpoint folds.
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
  /** Only subscribers see cursor and call updates, so control stays unknown until the local watch catches up. */
  readonly hasUnwatchedRun: (snapshot: HostSnapshotLike) => boolean;
  readonly project: (snapshot: HostSnapshotLike) => ActiveProjection;
  readonly getCursors: () => readonly Cursor[];
  /** A subscribed consumer counts as mounted: the first one starts the controller, the last one stops it. */
  readonly subscribeCursors: (listener: () => void) => () => void;
  /** Drops the cursors of ended runs and watches the running threads that matter most. */
  readonly sync: () => void;
}

function withCursor(cursors: readonly Cursor[], next: Cursor, isCurrentRun: boolean, openedAt: number): readonly Cursor[] {
  const known = cursors.find((entry) => entry.threadId === next.threadId && entry.targetId === next.targetId);
  const others = cursors.filter((entry) => entry !== known);
  if (!isCurrentRun) return others;
  if (extensionTabId(next.targetId) === null) return next.phase === "hidden" || next.phase === "resting" ? others : [...others, next];
  // The cursor rests after every call. An extension tab has nothing else to keep its card, its place and its name by.
  const isFirst = !cursors.some((entry) => entry.threadId === next.threadId && extensionTabId(entry.targetId) !== null);
  const tab = { ...next, since: known?.since ?? (isFirst ? 0 : openedAt) };
  return known ? cursors.map((entry) => (entry === known ? tab : entry)) : [...cursors, tab];
}

/** Share the card index, cursors and background watches once per host client. */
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
    const current = cursors.filter((entry) => runOf(entry.threadId) === entry.runId);
    const next = { threadId, targetId, phase: cursor.phase, runId, ...(cursor.label ? { label: cursor.label } : {}), ...(cursor.needsYou ? { needsYou: true } : {}) };
    // The host numbers a cursor from 1 when its tab takes over. One sent again after a reconnect is further on, and its tab may be older than any call here.
    const openedAt = cursor.identity.sequence === 1 ? client.getSnapshot().state.threads[threadId]?.lines.at(-1)?.seq ?? 0 : 0;
    setCursors(withCursor(current, next, runOf(threadId) === runId, openedAt));
  };
  // The host sends the open tabs again. Until then an extension tab stays known but hidden, so the calls that name no tab stay with the right one.
  const onCursorReset = (threadId: string | null) => setCursors(cursors.flatMap((entry) =>
    threadId !== null && entry.threadId !== threadId ? [entry] : extensionTabId(entry.targetId) === null ? [] : [{ ...entry, phase: "hidden" }]));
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
