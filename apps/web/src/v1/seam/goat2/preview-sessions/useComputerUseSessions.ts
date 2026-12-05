import { useEffect, useReducer, useRef, useState, useSyncExternalStore } from "react";
import { isKnownTurnItem, type ScreenCellImageRef, type ScreenTargetLabel } from "@goat2/contracts-rs";
import { isBrowserTabCursorTargetId } from "../../../../host/agentCursor.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { emptyState, type HostState } from "../../../../host/store.ts";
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

/** Each local thread with an active run: its card, its thread view, and the view's running items and lines (what
 * collectComputerUseSessions reads), in card order. */
function activeRunInputs(snapshot: HostSnapshotLike): unknown[] {
  const out: unknown[] = [];
  for (const card of Object.values(snapshot.state.cards)) {
    if (!card.activeRunId || card.archivedAt !== null || card.fenced || card.machine) continue;
    const view = snapshot.state.threads[card.id];
    out.push(card, view, view?.running, view?.lines);
  }
  return out;
}

/** The local threads with an active run, as one stable string (equal strings keep the subscriber quiet). */
function activeRunThreadIds(state: HostState): string {
  return Object.values(state.cards).filter((card) => card.activeRunId && card.archivedAt === null && !card.fenced && !card.machine).map((card) => card.id).sort().join("\0");
}

type Cursor = { readonly threadId: string; readonly targetId: string; readonly label?: string; readonly phase: string; readonly runId: string; readonly needsYou?: boolean };

/** A running call remains visible even before target metadata is available. */
export function collectComputerUseSessions(state: HostState, cursors: readonly Cursor[], now: number): PreviewCard[] {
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
export function hasActiveDesktopControl(state: HostState, cursors: readonly Cursor[]): boolean {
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

export function useComputerUseSessions({ trackPreviewExpiry = true }: { readonly trackPreviewExpiry?: boolean } = {}) {
  const client = useOptionalHostClient();
  const subscribe = client?.subscribe ?? noopSubscribe;
  const read: () => HostSnapshotLike = client?.getSnapshot ?? readEmptySnapshot;
  // PERF-P0-05: the app-root emergency stop coordinator (trackPreviewExpiry false) reads only the active run ids, the
  // stop state and whether desktop control is live, so it re-renders when one of those changes, not on every host
  // change (card changes, streamed text). The preview stack reads the whole snapshot.
  const lastActive = useRef<{ snapshot: HostSnapshotLike; active: unknown[] } | null>(null);
  // The preview stack draws the local threads with an active run and their thread views: a snapshot whose active cards
  // and views are the same objects keeps the previous one (other card frames, other threads' streamed text).
  const readActive = () => {
    const snapshot = read();
    const active = activeRunInputs(snapshot);
    const prev = lastActive.current;
    if (prev && prev.snapshot.computerUseState === snapshot.computerUseState && prev.active.length === active.length && prev.active.every((item, i) => item === active[i])) return prev.snapshot;
    lastActive.current = { snapshot, active };
    return snapshot;
  };
  const snapshot = useSyncExternalStore<HostSnapshotLike>(subscribe, trackPreviewExpiry ? readActive : readEmptySnapshot);
  const [cursors, setCursors] = useState<readonly Cursor[]>([]);
  const sessions = useAgentBrowserSessions((state) => (trackPreviewExpiry ? state.sessions : EMPTY_SESSIONS));
  const [, tick] = useReducer((n: number) => n + 1, 0);
  const activeIds = useSyncExternalStore(subscribe, () => activeRunThreadIds(read().state));
  const activeRuns = useSyncExternalStore(subscribe, () => Object.values(read().state.cards).filter((card) => card.activeRunId && card.archivedAt === null && !card.fenced && !card.machine).map((card) => JSON.stringify([card.id, card.activeRunId])).sort().join("\0"));
  const stopped = useSyncExternalStore(subscribe, () => read().computerUseState?.emergencyStopped === true);
  const desktopControl = useSyncExternalStore(subscribe, () => hasActiveDesktopControl(read().state, cursors));
  const now = Date.now();
  let expiry = Infinity;
  if (trackPreviewExpiry) for (const card of Object.values(snapshot.state.cards)) {
    if (!card.activeRunId || card.archivedAt !== null || card.fenced || card.machine) continue;
    for (const line of snapshot.state.threads[card.id]?.lines ?? []) {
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
  const cards = trackPreviewExpiry ? collectComputerUseSessions(snapshot.state, cursors, now) : [];
  if (trackPreviewExpiry) {
    for (const session of Object.values(sessions)) {
      if (session.environmentId !== GOAT2_ENVIRONMENT_ID || threadKeyParts(session.threadId)) continue;
      const thread = snapshot.state.cards[session.threadId];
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
