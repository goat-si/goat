import { useEffect, useReducer, useState, useSyncExternalStore } from "react";
import { isKnownTurnItem, type ScreenCellImageRef, type ScreenTargetLabel } from "@goat2/contracts-rs";
import { isBrowserTabCursorTargetId } from "../../../../host/agentCursor.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { emptyState, type HostState } from "../../../../host/store.ts";
import { screenCellImagesByToolItem } from "../timeline/screenCellThumbnails.tsx";
import type { PreviewCard } from "./PreviewSessionStack.tsx";
import { useAgentBrowserSessions } from "./agentBrowserSessions.ts";

const SCREEN_TOOL = /(?:^|__)goat_screen_run$/i;
const RECENT_MS = 60_000;
const EMPTY_SNAPSHOT = { state: emptyState(), connection: "closed" as const, fromCache: false, outbox: [], demo: null };
const noopSubscribe = () => () => {};

type Cursor = { readonly threadId: string; readonly targetId: string; readonly label?: string; readonly phase: string; readonly runId: string };

/** Project only known targets: a screen cell carries images but not target identity. */
export function collectComputerUseSessions(state: HostState, cursors: readonly Cursor[], now: number): PreviewCard[] {
  const result = new Map<string, PreviewCard>();
  for (const card of Object.values(state.cards)) {
    if (!card.activeRunId || card.archivedAt !== null || card.fenced || card.machine) continue;
    const view = state.threads[card.id];
    if (!view) continue;
    const images = screenCellImagesByToolItem(view.lines);
    const latestImages = new Map<string, ScreenCellImageRef>();
    const runningScreen = Object.values(view.running).some((item) => isKnownTurnItem(item) && item.type === "dynamic_tool" && typeof item.toolName === "string" && SCREEN_TOOL.test(item.toolName));
    const add = (target: ScreenTargetLabel, image?: ScreenCellImageRef, tabId?: string) => {
      if ((target.kind !== "app" && target.kind !== "tab") || !target.label) return;
      const id = JSON.stringify([card.id, target.kind, target.bundleId ?? target.label, tabId ?? ""]);
      const previous = result.get(id);
      result.set(id, { id, threadId: card.id, target: target.label, thread: card.title, status: "working", kind: target.kind === "tab" ? "browser" : "desktop", ...(target.bundleId ? { bundleId: target.bundleId } : {}), ...(image ? { imageRef: image } : previous?.imageRef ? { imageRef: previous.imageRef } : {}), ...(tabId ? { tabId } : {}) });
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
      for (const target of running) add(target, latestImages.get(JSON.stringify([target.kind, target.bundleId ?? target.label])));
    }
    // Cursor frames can identify a tab even before the first screen_run has completed.
    for (const cursor of cursors) {
      if (cursor.threadId !== card.id || cursor.runId !== card.activeRunId || cursor.phase === "hidden" || cursor.phase === "resting") continue;
      const browser = isBrowserTabCursorTargetId(cursor.targetId) || /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(cursor.targetId);
      const tabId = browser ? cursor.targetId.replace(/^(?:tab|browser|page|webview)[:_-]/i, "") : undefined;
      const parts = cursor.label?.replace(/^GOAT\s*[·—-]\s*/i, "").split(/\s*·\s*/);
      const label = parts && parts.length > 1 ? parts[0] : undefined;
      const existing = [...result.values()].filter((entry) => entry.threadId === card.id && entry.kind === (browser ? "browser" : "desktop") && (entry.target === label || (browser && (entry.tabId === tabId || (!label && !entry.tabId)))));
      if (existing.length === 1 && tabId) {
        const found = existing[0]!;
        result.set(found.id, { ...found, tabId });
      } else if (!existing.length && label) {
        add({ kind: browser ? "tab" : "app", label }, undefined, tabId);
      }
    }
    // Add the title fallback after cursor frames so an identified app or tab never gains a
    // second empty card. A cell names its targets only when it ends.
    for (const item of Object.values(view.running)) {
      if (!isKnownTurnItem(item) || item.type !== "dynamic_tool" || !item.toolName || !SCREEN_TOOL.test(item.toolName)) continue;
      const running = item.outputMeta?.screenRun?.targets ?? [];
      if (running.length === 0 && ![...result.values()].some((entry) => entry.threadId === card.id)) {
        const title = typeof item.title === "string" && item.title.trim() ? item.title.trim().slice(0, 80) : undefined;
        if (title) add({ kind: "app", label: title } as ScreenTargetLabel);
      }
    }
  }
  return [...result.values()];
}

export function useComputerUseSessions() {
  const client = useOptionalHostClient();
  const snapshot = useSyncExternalStore(client?.subscribe ?? noopSubscribe, client?.getSnapshot ?? (() => EMPTY_SNAPSHOT));
  const [cursors, setCursors] = useState<readonly Cursor[]>([]);
  const sessions = useAgentBrowserSessions((state) => state.sessions);
  const [, tick] = useReducer((n: number) => n + 1, 0);
  const activeIds = Object.values(snapshot.state.cards).filter((card) => card.activeRunId && card.archivedAt === null && !card.fenced && !card.machine).map((card) => card.id).sort().join("\0");
  useEffect(() => {
    if (!client) return;
    const unwatch = activeIds ? activeIds.split("\0").map((id) => client.watchThread(id)) : [];
    return () => { for (const stop of unwatch) stop(); };
  }, [client, activeIds]);
  useEffect(() => {
    if (!client) return;
    const off = client.subscribeAgentCursor(({ threadId, snapshot: cursor }) => {
      setCursors((previous) => [...previous.filter((entry) => entry.threadId !== threadId || entry.targetId !== cursor.identity.targetId), { threadId, targetId: cursor.identity.targetId, phase: cursor.phase, runId: cursor.identity.runId, ...(cursor.label ? { label: cursor.label } : {}) }]);
    });
    const reset = client.subscribeAgentCursorReset((threadId) => setCursors((previous) => threadId === null ? [] : previous.filter((entry) => entry.threadId !== threadId)));
    const timer = window.setInterval(tick, 1000);
    return () => { off(); reset(); window.clearInterval(timer); };
  }, [client]);
  const cards = collectComputerUseSessions(snapshot.state, cursors, Date.now());
  for (const session of Object.values(sessions)) {
    const thread = snapshot.state.cards[session.threadId];
    if (!thread?.activeRunId || thread.archivedAt !== null || thread.fenced || thread.machine) continue;
    let target = session.url || "Browser";
    try { target = new URL(target).hostname || target; } catch { /* Keep the supplied label. */ }
    const existing = cards.find((card) => card.threadId === session.threadId && card.kind === "browser" && (card.tabId === session.tabId || card.tabId === session.runtimeTabId || (!card.tabId && card.target === target)));
    if (existing) { const index = cards.indexOf(existing); cards[index] = { ...existing, tabId: session.tabId }; }
    else cards.push({ id: JSON.stringify([session.threadId, "tab", session.runtimeTabId]), threadId: session.threadId, target, thread: thread.title, status: "working", kind: "browser", tabId: session.tabId });
  }
  return { cards, stopped: snapshot.computerUseState?.emergencyStopped === true, client };
}
