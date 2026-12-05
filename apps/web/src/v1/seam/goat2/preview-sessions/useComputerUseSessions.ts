import { useEffect, useReducer, useRef, useState, useSyncExternalStore } from "react";
import { isKnownTurnItem, type ScreenCellImageRef, type ScreenTargetLabel } from "@goat2/contracts-rs";
import { isBrowserTabCursorTargetId } from "../../../../host/agentCursor.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { emptyState, type HostState } from "../../../../host/store.ts";
import { changedCardKeys, isPublishedReplacement } from "../../../../host/cardRevisions.ts";
import { threadKeyParts } from "../../../../host/threadIdentity.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { screenCellImagesByToolItem } from "../timeline/screenCellThumbnails.tsx";
import type { PreviewCard } from "./PreviewSessionStack.tsx";
import { type AgentBrowserSession, useAgentBrowserSessions } from "./agentBrowserSessions.ts";

const SCREEN_TOOL = /(?:^|__)goat_screen_run$/i;
const RECENT_MS = 60_000;
const EMPTY_SNAPSHOT = { state: emptyState(), connection: "closed" as const, fromCache: false, outbox: [], demo: null };
const EMPTY_SESSIONS: Readonly<Record<string, AgentBrowserSession>> = {};
const noopSubscribe = () => () => {};
const readEmptySnapshot = () => EMPTY_SNAPSHOT;

type HostSnapshotLike = { readonly state: HostState; readonly computerUseState?: { readonly emergencyStopped?: boolean } | undefined };

type Card = HostState["cards"][string];
type SessionState = Pick<HostState, "cards" | "threads">;

function eligible(card: Card | undefined): card is Card {
  return !!card?.activeRunId && card.archivedAt === null && !card.fenced && !card.machine;
}

interface ActiveProjection {
  readonly cards: readonly Card[];
  readonly state: SessionState;
  readonly ids: string;
  readonly runs: string;
}

const NO_ACTIVE: ActiveProjection = { cards: [], state: { cards: {}, threads: {} }, ids: "", runs: "" };
const readNoActive = () => NO_ACTIVE;

/** A mounted session consumer indexes local keys in store order. Its results hold only active local cards and views. */
export function createActiveProjection() {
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
      if (!card || card.machine) continue;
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
      const wasLocal = order !== undefined;
      const isLocal = card?.machine == null;
      if (!card || wasLocal !== isLocal) {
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

    const nextInputs: unknown[] = [];
    for (const key of keys) {
      const card = cards[key];
      if (!card) continue;
      const view = snapshot.state.threads[card.id];
      nextInputs.push(key, card, card.id, card.activeRunId, card.title, view, view?.running, view?.lines);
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
      const view = snapshot.state.threads[card.id];
      if (view) state.threads[card.id] = view;
    }
    result = {
      cards: active, state,
      ids: active.map((card) => card.id).sort().join("\0"),
      runs: active.map((card) => JSON.stringify([card.id, card.activeRunId])).sort().join("\0"),
    };
    return result;
  };
}

type Cursor = { readonly threadId: string; readonly targetId: string; readonly label?: string; readonly phase: string; readonly runId: string; readonly needsYou?: boolean };

/** A running call remains visible even before target metadata is available. */
export function collectComputerUseSessions(state: SessionState, cursors: readonly Cursor[], now: number): PreviewCard[] {
  const result = new Map<string, PreviewCard>();
  for (const card of Object.values(state.cards)) {
    if (!card.activeRunId || card.archivedAt !== null || card.fenced || card.machine) continue;
    const runId = card.activeRunId;
    const view = state.threads[card.id];
    if (!view) continue;
    const images = screenCellImagesByToolItem(view.lines);
    const latestImages = new Map<string, ScreenCellImageRef>();
    const add = (target: ScreenTargetLabel, image?: ScreenCellImageRef, tabId?: string) => {
      if ((target.kind !== "app" && target.kind !== "tab") || !target.label) return;
      const id = JSON.stringify([card.id, card.activeRunId, target.kind, target.bundleId ?? target.label, tabId ?? ""]);
      const previous = result.get(id);
      result.set(id, { id, threadId: card.id, target: target.label, thread: card.title, status: "working", kind: target.kind === "tab" ? "browser" : "desktop", runId, ...(target.bundleId ? { bundleId: target.bundleId } : {}), ...(image ? { imageRef: image } : previous?.imageRef ? { imageRef: previous.imageRef } : {}), ...(tabId ? { tabId } : {}) });
    };
    for (const line of view.lines) {
      if (line.type !== "item.completed" || line.runId !== card.activeRunId || !isKnownTurnItem(line.item)) continue;
      const item = line.item;
      if (item.type !== "dynamic_tool" || !item.toolName || !SCREEN_TOOL.test(item.toolName)) continue;
      const age = now - Date.parse(item.completedAt ?? line.at);
      const targetList = item.outputMeta?.screenRun?.targets ?? [];
      // A cell containing several targets does not say which target an image shows.
      const image = targetList.length === 1 ? images.get(item.id)?.images.at(-1) : undefined;
      for (const target of targetList) {
        const key = JSON.stringify([target.kind, target.bundleId ?? target.label]);
        if (image) latestImages.set(key, image);
        if (Number.isFinite(age) && age >= 0 && age <= RECENT_MS) add(target, image);
      }
    }
    for (const item of Object.values(view.running)) {
      if (!isKnownTurnItem(item) || item.type !== "dynamic_tool" || !item.toolName || !SCREEN_TOOL.test(item.toolName)) continue;
      const running = item.outputMeta?.screenRun?.targets ?? [];
      const identified = running.filter((target) => (target.kind === "app" || target.kind === "tab") && target.label);
      for (const target of identified) add(target, latestImages.get(JSON.stringify([target.kind, target.bundleId ?? target.label])));
      if (!identified.length) {
        const id = JSON.stringify([card.id, card.activeRunId, "unresolved", item.id]);
        result.set(id, { id, threadId: card.id, target: "", thread: card.title, status: "working", kind: "unresolved" });
      }
    }
    // Cursor target IDs do not carry an authoritative kind or call identity. Only
    // enrich an already identified browser card; never resolve a running call from it.
    for (const cursor of cursors) {
      if (cursor.threadId !== card.id || cursor.runId !== card.activeRunId || cursor.phase === "hidden" || cursor.phase === "resting" || !isBrowserTabCursorTargetId(cursor.targetId)) continue;
      const tabId = cursor.targetId.replace(/^(?:tab|browser|page|webview)[:_-]/i, "");
      const parts = cursor.label?.replace(/^GOAT\s*[·—-]\s*/i, "").split(/\s*·\s*/);
      const label = parts && parts.length > 1 ? parts[0] : undefined;
      const existing = [...result.values()].filter((entry) => entry.threadId === card.id && entry.kind === "browser" && label && entry.target === label);
      if (existing.length === 1) {
        const found = existing[0]!;
        result.set(found.id, { ...found, tabId });
      }
    }
  }
  return [...result.values()];
}

/**
 * True only while desktop Computer Use is actively controlling a surface on a live local thread:
 * either a live desktop cursor is moving/acting/thinking (not needing user input) or a running
 * `goat_screen_run` tool call targets an app. Completed desktop cards retained for preview
 * display during `RECENT_MS` do not count as active control.
 */
export function hasActiveDesktopControl(state: SessionState, cursors: readonly Cursor[]): boolean {
  for (const cursor of cursors) {
    const card = state.cards[cursor.threadId];
    if (
      card &&
      card.activeRunId === cursor.runId &&
      card.archivedAt === null &&
      !card.fenced &&
      !card.machine &&
      !cursor.needsYou &&
      !isBrowserTabCursorTargetId(cursor.targetId) &&
      (cursor.phase === "moving" || cursor.phase === "acting" || cursor.phase === "thinking")
    ) {
      return true;
    }
  }
  for (const card of Object.values(state.cards)) {
    if (!card.activeRunId || card.archivedAt !== null || card.fenced || card.machine) continue;
    const view = state.threads[card.id];
    if (!view) continue;
    for (const item of Object.values(view.running)) {
      if (!isKnownTurnItem(item) || item.type !== "dynamic_tool" || !item.toolName || !SCREEN_TOOL.test(item.toolName)) continue;
      const targets = item.outputMeta?.screenRun?.targets ?? [];
      if (targets.some((target) => target.kind === "app")) return true;
    }
  }
  return false;
}

/** Collects masked-until-open preview cards for one active remote-machine thread (S5 Rule 5). */
export function collectRemoteThreadPreviewCards(
  card: Card | null | undefined,
  view: HostState["threads"][string] | null | undefined,
  threadKeyId: string,
  now: number,
): PreviewCard[] {
  if (!card || !card.machine || !card.activeRunId || card.archivedAt !== null || card.fenced || !view) {
    return [];
  }
  const machine = card.machine;
  const runId = card.activeRunId;
  const result = new Map<string, PreviewCard>();
  const images = screenCellImagesByToolItem(view.lines);
  const latestImages = new Map<string, ScreenCellImageRef>();
  const add = (target: ScreenTargetLabel, image?: ScreenCellImageRef) => {
    if ((target.kind !== "app" && target.kind !== "tab") || !target.label) return;
    const id = JSON.stringify([threadKeyId, runId, target.kind, target.bundleId ?? target.label, ""]);
    const previous = result.get(id);
    result.set(id, {
      id,
      threadId: threadKeyId,
      machine,
      target: target.label,
      thread: card.title,
      status: "working",
      kind: target.kind === "tab" ? "browser" : "desktop",
      runId,
      ...(target.bundleId ? { bundleId: target.bundleId } : {}),
      ...(image ? { imageRef: image } : previous?.imageRef ? { imageRef: previous.imageRef } : {}),
    });
  };
  for (const line of view.lines) {
    if (line.type !== "item.completed" || line.runId !== runId || !isKnownTurnItem(line.item)) continue;
    const item = line.item;
    if (item.type !== "dynamic_tool" || !item.toolName || !SCREEN_TOOL.test(item.toolName)) continue;
    const age = now - Date.parse(item.completedAt ?? line.at);
    const targetList = item.outputMeta?.screenRun?.targets ?? [];
    const image = targetList.length === 1 ? images.get(item.id)?.images.at(-1) : undefined;
    for (const target of targetList) {
      const key = JSON.stringify([target.kind, target.bundleId ?? target.label]);
      if (image) latestImages.set(key, image);
      if (Number.isFinite(age) && age >= 0 && age <= RECENT_MS) add(target, image);
    }
  }
  for (const item of Object.values(view.running)) {
    if (!isKnownTurnItem(item) || item.type !== "dynamic_tool" || !item.toolName || !SCREEN_TOOL.test(item.toolName)) continue;
    const running = item.outputMeta?.screenRun?.targets ?? [];
    const identified = running.filter((target) => (target.kind === "app" || target.kind === "tab") && target.label);
    for (const target of identified) add(target, latestImages.get(JSON.stringify([target.kind, target.bundleId ?? target.label])));
    if (!identified.length) {
      const id = JSON.stringify([threadKeyId, runId, "unresolved", item.id]);
      result.set(id, { id, threadId: threadKeyId, machine, target: "", thread: card.title, status: "working", kind: "unresolved", runId });
    }
  }
  return [...result.values()];
}

export function useComputerUseSessions({
  trackPreviewExpiry = true,
  threadId,
}: { readonly trackPreviewExpiry?: boolean; readonly threadId?: string | undefined } = {}) {
  const client = useOptionalHostClient();
  const subscribe = client?.subscribe ?? noopSubscribe;
  const read: () => HostSnapshotLike = client?.getSnapshot ?? readEmptySnapshot;
  // PERF-P0-05: the app-root emergency stop coordinator (trackPreviewExpiry false) reads only the active run ids, the
  // stop state and whether desktop control is live, so it re-renders when one of those changes, not on every host
  // change (card changes, streamed text). The preview stack observes active local cards and their views.
  const projection = useRef<ReturnType<typeof createActiveProjection> | null>(null);
  if (!projection.current) projection.current = createActiveProjection();
  const project = projection.current;
  const readActive = () => project(read());
  const active = useSyncExternalStore(subscribe, trackPreviewExpiry ? readActive : readNoActive);
  const remoteCard = useSyncExternalStore(subscribe, () => {
    if (!trackPreviewExpiry || !threadId) return null;
    const card = read().state.cards[threadId];
    return card?.machine ? card : null;
  });
  const remoteView = useSyncExternalStore(subscribe, () => {
    if (!trackPreviewExpiry || !threadId) return null;
    const st = read().state;
    const card = st.cards[threadId];
    if (!card?.machine) return null;
    return st.threads[threadId] ?? st.threads[card.id] ?? null;
  });
  const [cursors, setCursors] = useState<readonly Cursor[]>([]);
  const sessions = useAgentBrowserSessions((state) => (trackPreviewExpiry ? state.sessions : EMPTY_SESSIONS));
  const [, tick] = useReducer((n: number) => n + 1, 0);
  const activeIds = useSyncExternalStore(subscribe, () => readActive().ids);
  const activeRuns = useSyncExternalStore(subscribe, () => readActive().runs);
  const stopped = useSyncExternalStore(subscribe, () => read().computerUseState?.emergencyStopped === true);
  const desktopControl = useSyncExternalStore(subscribe, () => hasActiveDesktopControl(readActive().state, cursors));
  const now = Date.now();
  let expiry = Infinity;
  if (trackPreviewExpiry) for (const card of active.cards) {
    if (!card.activeRunId || card.archivedAt !== null || card.fenced || card.machine) continue;
    for (const line of active.state.threads[card.id]?.lines ?? []) {
      if (line.type !== "item.completed" || line.runId !== card.activeRunId || !isKnownTurnItem(line.item)) continue;
      const item = line.item;
      if (item.type !== "dynamic_tool" || !item.toolName || !SCREEN_TOOL.test(item.toolName)) continue;
      if (!item.outputMeta?.screenRun?.targets?.some((target) => (target.kind === "app" || target.kind === "tab") && target.label)) continue;
      const at = Date.parse(item.completedAt ?? line.at);
      if (Number.isFinite(at)) {
        if (at > now && at - now <= RECENT_MS) expiry = Math.min(expiry, at);
        else if (at <= now && at + RECENT_MS >= now) expiry = Math.min(expiry, at + RECENT_MS + 1);
      }
    }
  }
  if (trackPreviewExpiry && remoteCard?.activeRunId && remoteCard.archivedAt === null && !remoteCard.fenced && remoteView) {
    for (const line of remoteView.lines) {
      if (line.type !== "item.completed" || line.runId !== remoteCard.activeRunId || !isKnownTurnItem(line.item)) continue;
      const item = line.item;
      if (item.type !== "dynamic_tool" || !item.toolName || !SCREEN_TOOL.test(item.toolName)) continue;
      if (!item.outputMeta?.screenRun?.targets?.some((target) => (target.kind === "app" || target.kind === "tab") && target.label)) continue;
      const at = Date.parse(item.completedAt ?? line.at);
      if (Number.isFinite(at)) {
        if (at > now && at - now <= RECENT_MS) expiry = Math.min(expiry, at);
        else if (at <= now && at + RECENT_MS >= now) expiry = Math.min(expiry, at + RECENT_MS + 1);
      }
    }
  }
  useEffect(() => {
    if (!client) return;
    const unwatch = activeIds ? activeIds.split("\0").map((id) => client.watchThread(id)) : [];
    return () => { for (const stop of unwatch) stop(); };
  }, [client, activeIds]);
  useEffect(() => {
    if (!client) return;
    const off = client.subscribeAgentCursor(({ threadId, snapshot: cursor }) => {
      setCursors((previous) => {
        const kept = previous.filter((entry) => read().state.cards[entry.threadId]?.activeRunId === entry.runId && (entry.threadId !== threadId || entry.targetId !== cursor.identity.targetId));
        if (cursor.phase === "hidden" || cursor.phase === "resting" || read().state.cards[threadId]?.activeRunId !== cursor.identity.runId) return kept;
        return [...kept, { threadId, targetId: cursor.identity.targetId, phase: cursor.phase, runId: cursor.identity.runId, ...(cursor.label ? { label: cursor.label } : {}), ...(cursor.needsYou ? { needsYou: true } : {}) }];
      });
    });
    const reset = client.subscribeAgentCursorReset((threadId) => setCursors((previous) => threadId === null ? [] : previous.filter((entry) => entry.threadId !== threadId)));
    return () => { off(); reset(); };
  }, [client]);
  // oxlint-disable-next-line goat/react-effect-budget -- prunes ended-run cursors and schedules one exact-expiry timer for completed CUA preview cards
  useEffect(() => {
    setCursors((previous) => {
      const kept = previous.filter((entry) => read().state.cards[entry.threadId]?.activeRunId === entry.runId);
      return kept.length === previous.length ? previous : kept;
    });
    const timer = Number.isFinite(expiry) ? window.setTimeout(tick, Math.max(1, expiry - Date.now())) : null;
    return () => { if (timer !== null) window.clearTimeout(timer); };
  }, [client, activeRuns, expiry]);
  const cards = trackPreviewExpiry ? collectComputerUseSessions(active.state, cursors, now) : [];
  if (trackPreviewExpiry && threadId && remoteCard) {
    cards.push(...collectRemoteThreadPreviewCards(remoteCard, remoteView, threadId, now));
  }
  if (trackPreviewExpiry) {
    for (const session of Object.values(sessions)) {
      if (session.environmentId !== GOAT2_ENVIRONMENT_ID || threadKeyParts(session.threadId)) continue;
      const thread = active.state.cards[session.threadId];
      if (!thread?.activeRunId || thread.archivedAt !== null || thread.fenced || thread.machine) continue;
      let target = session.url || "Browser";
      try {
        target = new URL(target).hostname || target;
      } catch {
        /* Keep the supplied label. */
      }
      const existing = cards.find(
        (card) =>
          card.threadId === session.threadId &&
          card.kind === "browser" &&
          (card.tabId === session.tabId || card.tabId === session.runtimeTabId),
      );
      if (existing) {
        const index = cards.indexOf(existing);
        cards[index] = { ...existing, tabId: session.tabId };
      } else {
        cards.push({
          id: JSON.stringify([session.threadId, "tab", session.runtimeTabId]),
          threadId: session.threadId,
          target,
          thread: thread.title,
          status: "working",
          kind: "browser",
          tabId: session.tabId,
        });
      }
    }
  }
  const desktopActive = !stopped && desktopControl;
  return { cards, desktopActive, stopped, client };
}
