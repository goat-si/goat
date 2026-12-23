import { useEffect, useReducer, useRef, useState, useSyncExternalStore } from "react";
import { useRenderPhase } from "../lib/renderPhase.ts";
import { isKnownTurnItem, type ScreenCellImageRef, type ScreenTargetLabel } from "@goat2/contracts-rs";
import { extractBrowserTabIdFromCursorTargetId, extractRuntimeTabId, isBrowserTabCursorTargetId, isPhoneCursorTargetId } from "../host/agentCursor.ts";
import { deriveThreadCached, useOptionalHostClient } from "../host/HostProvider.tsx";
import { emptyState, type HostState } from "../host/store.ts";
import { changedCardKeys, isPublishedReplacement } from "../host/cardRevisions.ts";
import { threadKey, threadKeyParts } from "../host/threadIdentity.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { screenCellImagesByToolItem } from "../timeline/screenCellThumbnails.tsx";
import { type BrowserEngineInfo, browserEnginesByToolItem } from "../browser/browserEngineChoice.ts";
import type { PreviewCard } from "./PreviewSessionStack.tsx";
import {
  type AgentBrowserSession,
  isAgentBrowserTabClosed,
  useAgentBrowserSessions,
} from "./agentBrowserSessions.ts";

const SCREEN_TOOL = /(?:^|__)goat_screen_run$/i;
const RECENT_MS = 60_000;
/**
 * After a screen cell ends, its card keeps watching the live picture this long while the run goes on,
 * so the next cell (usually seconds later) continues the same live view without a flicker.
 */
export const CELL_END_LINGER_MS = 5_000;
const EMPTY_SNAPSHOT = { state: emptyState(), connection: "closed" as const, fromCache: false, outbox: [], demo: null };
const EMPTY_SESSIONS: Readonly<Record<string, AgentBrowserSession>> = {};
const EMPTY_CLOSED_TABS: Readonly<Record<string, true>> = {};
const REGISTRABLE_TLDS = new Set([
  "com", "org", "net", "io", "dev", "app", "ai", "co", "me", "xyz",
  "info", "edu", "gov", "de", "fr", "nl", "ch", "se", "no", "fi", "dk",
  "it", "es", "pl", "cz", "ca", "us", "eu",
]);

/** Extracts a concise display hostname for a live browser tab URL (stripping leading `www.`). */
export function displayBrowserTarget(rawUrl: string | null): string {
  if (!rawUrl) return "Browser";
  try {
    const host = new URL(rawUrl).hostname.replace(/\.$/, "").toLowerCase();
    if (!host) return rawUrl;
    if (host === "localhost" || host.endsWith(".localhost") || host === "127.0.0.1" || host === "::1" || host === "[::1]") {
      return "localhost";
    }
    return host.replace(/^www\./, "") || host;
  } catch {
    return rawUrl;
  }
}

/** Normalizes a URL or domain label to a comparable registrable domain (matching host `note_tab_url`). */
export function normalizeBrowserDomain(labelOrUrl: string | null | undefined): string | null {
  if (!labelOrUrl) return null;
  const trimmed = labelOrUrl.trim();
  if (!trimmed) return null;
  let host = trimmed;
  try {
    host = new URL(trimmed).hostname || trimmed;
  } catch {
    /* Already a bare hostname/domain label. */
  }
  const clean = host.replace(/\.$/, "").toLowerCase().replace(/^www\./, "");
  if (clean === "localhost" || clean.endsWith(".localhost") || clean === "127.0.0.1" || clean === "::1" || clean === "[::1]") {
    return "localhost";
  }
  const parts = clean.split(".").filter(Boolean);
  const tld = parts.at(-1);
  if (parts.length >= 2 && tld && REGISTRABLE_TLDS.has(tld)) {
    return `${parts[parts.length - 2]}.${tld}`;
  }
  return clean;
}
const noopSubscribe = () => () => {};
const readEmptySnapshot = () => EMPTY_SNAPSHOT;

type HostSnapshotLike = { readonly state: HostState; readonly computerUseState?: { readonly emergencyStopped?: boolean } | undefined };

type Card = HostState["cards"][string];
type SessionState = Pick<HostState, "cards" | "threads">;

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
}

const NO_ACTIVE: ActiveProjection = { cards: [], state: { cards: {}, threads: {} }, ids: "", runs: "" };
const readNoActive = () => NO_ACTIVE;

/**
 * A mounted session consumer indexes card keys in store order. Its results hold active cards (local and remote) and
 * their views; `ids` lists only local ones, the threads this hook subscribes itself (a remote card shows once its view
 * is loaded by the thread that shows it).
 * PERF-P0-05: a result changes only with what its readers use from a card (id, title, run, archive, fence, machine)
 * or with the parts of a view they use (its lines, running items and checkpoint fold), so a running thread's routine
 * frame (updatedAt, seqs, latest answer, context usage) or its streamed text keeps the result, its cards and its views as
 * they were when it was made: a reader of state.threads here must not read a view's streaming text.
 */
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

    const nextInputs: unknown[] = [];
    for (const key of keys) {
      const card = cards[key];
      if (!card) continue;
      const view = snapshot.state.threads[key];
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
      const view = snapshot.state.threads[key];
      if (view) state.threads[key] = view;
    }
    const local = active.filter((card) => !card.machine);
    result = {
      cards: active, state,
      ids: local.map((card) => card.id).sort().join("\0"),
      runs: active.map((card) => JSON.stringify([card.id, card.activeRunId])).sort().join("\0"),
    };
    return result;
  };
}

type Cursor = { readonly threadId: string; readonly targetId: string; readonly label?: string; readonly phase: string; readonly runId: string; readonly needsYou?: boolean };

/** Replaces `replacedKey` with `nextKey` at its existing Map slot so card upgrades never flip PiP order (UI-BR-2). */
function setCardPreservingOrder(
  map: Map<string, PreviewCard>,
  replacedKey: string | undefined,
  nextKey: string,
  value: PreviewCard,
): void {
  if (replacedKey !== undefined && replacedKey !== nextKey && map.has(replacedKey) && !map.has(nextKey)) {
    const entries = [...map.entries()];
    map.clear();
    for (const [k, v] of entries) {
      if (k === replacedKey) map.set(nextKey, value);
      else map.set(k, v);
    }
    return;
  }
  if (replacedKey !== undefined && replacedKey !== nextKey) {
    map.delete(replacedKey);
  }
  map.set(nextKey, value);
}

function stableCardOrderKey(card: PreviewCard): string {
  if (card.kind === "browser") {
    if (card.tabId) return `browser-tab:${card.threadId ?? ""}:${card.tabId}`;
    return `browser-domain:${card.threadId ?? ""}:${normalizeBrowserDomain(card.target) ?? card.target}`;
  }
  if (card.kind === "desktop") {
    return `desktop:${card.threadId ?? ""}:${card.bundleId ?? card.target}`;
  }
  return `card:${card.id}`;
}

/**
 * Pure first-seen line index per card identity across the active run's `screen_run` history
 * (including lines older than `RECENT_MS`), so a live browser tab whose earlier `screen_run` cell
 * aged out past `RECENT_MS` keeps its original PiP slot without mutating React refs during render.
 */
function buildFirstSeenLineIndices(state: SessionState): Map<string, number> {
  const firstSeen = new Map<string, number>();
  let seq = 0;
  for (const [key, card] of Object.entries(state.cards)) {
    if (!card.activeRunId || card.archivedAt !== null || card.fenced) continue;
    const view = state.threads[key];
    if (!view) continue;
    for (const line of view.lines) {
      if (line.type !== "item.completed" || line.runId !== card.activeRunId || !isKnownTurnItem(line.item)) continue;
      const item = line.item;
      if (item.type !== "dynamic_tool" || !item.toolName || !SCREEN_TOOL.test(item.toolName)) continue;
      const targets = item.outputMeta?.screenRun?.targets ?? [];
      for (const target of targets) {
        if ((target.kind !== "app" && target.kind !== "tab") || !target.label) continue;
        const pos = seq++;
        if (target.kind === "tab") {
          const normTab = target.tabId ? (extractRuntimeTabId(target.tabId) ?? target.tabId) : undefined;
          const domainKey = `browser-domain:${key}:${normalizeBrowserDomain(target.label) ?? target.label}`;
          if (normTab) {
            const tabKey = `browser-tab:${key}:${normTab}`;
            if (!firstSeen.has(tabKey)) {
              const inherited = firstSeen.get(domainKey);
              firstSeen.set(tabKey, inherited ?? pos);
            }
          }
          if (!firstSeen.has(domainKey)) firstSeen.set(domainKey, pos);
        } else {
          const labelKey = `desktop:${key}:${target.label}`;
          if (target.bundleId) {
            const bundleKey = `desktop:${key}:${target.bundleId}`;
            if (!firstSeen.has(bundleKey)) {
              const inherited = firstSeen.get(labelKey);
              firstSeen.set(bundleKey, inherited ?? pos);
            }
          }
          if (!firstSeen.has(labelKey)) firstSeen.set(labelKey, pos);
        }
      }
    }
  }
  return firstSeen;
}

/** A running call remains visible even before target metadata is available. */
export function collectComputerUseSessions(state: SessionState, cursors: readonly Cursor[], now: number): PreviewCard[] {
  const result = new Map<string, PreviewCard>();
  for (const [key, card] of Object.entries(state.cards)) {
    if (!card.activeRunId || card.archivedAt !== null || card.fenced) continue;
    const runId = card.activeRunId;
    // A thread on another machine: only its app targets get a card here (desktop live view relayed from that machine);
    // its browser tabs belong to the browser panel's remote path. machine names where Stop and the picture go.
    const machine = card.machine ?? undefined;
    const view = state.threads[key];
    if (!view) continue;
    const images = screenCellImagesByToolItem(view.lines);
    const engines = browserEnginesByToolItem(view.lines);
    const latestImages = new Map<string, ScreenCellImageRef>();
    const openHandoff = deriveThreadCached(view).openRequests.find((req) => req.kind === "handoff");
    const handoffReason = openHandoff
      ? (openHandoff.handoff?.title.trim() || openHandoff.summary.trim() || undefined)
      : undefined;
    const add = (
      target: ScreenTargetLabel,
      image?: ScreenCellImageRef,
      tabId?: string,
      status: PreviewCard["status"] = "working",
      lingering = false,
      engineInfo?: BrowserEngineInfo,
    ) => {
      if ((target.kind !== "app" && target.kind !== "tab") || !target.label) return;
      if (machine && target.kind !== "app") return;
      let resolvedBundleId = target.bundleId;
      const rawTabId = tabId ?? target.tabId;
      const explicitRuntimeTabId = rawTabId !== undefined && extractRuntimeTabId(rawTabId) !== null ? rawTabId : undefined;
      let resolvedTabId =
        target.kind === "tab" && rawTabId
          ? (extractRuntimeTabId(rawTabId) ?? rawTabId)
          : undefined;
      let mergedPrevious: PreviewCard | undefined;
      let replacedId: string | undefined;
      if (target.kind === "app") {
        const labelOnlyId = JSON.stringify([key, card.activeRunId, "app", target.label, ""]);
        if (resolvedBundleId) {
          const withoutBundle = result.get(labelOnlyId);
          if (withoutBundle && !withoutBundle.bundleId) {
            mergedPrevious = withoutBundle;
            replacedId = labelOnlyId;
          }
        } else {
          const existingWithBundle = [...result.values()].find(
            (entry) =>
              entry.threadId === key &&
              entry.runId === runId &&
              entry.kind === "desktop" &&
              entry.target === target.label &&
              entry.bundleId !== undefined,
          );
          if (existingWithBundle) {
            resolvedBundleId = existingWithBundle.bundleId;
            mergedPrevious = existingWithBundle;
          }
        }
      } else {
        const normalizedDomain = normalizeBrowserDomain(target.label);
        if (resolvedTabId) {
          const domainOnlyMatches = [...result.values()].filter(
            (entry) =>
              entry.threadId === key &&
              entry.runId === runId &&
              entry.kind === "browser" &&
              !entry.tabId &&
              normalizedDomain !== null &&
              normalizeBrowserDomain(entry.target) === normalizedDomain,
          );
          if (domainOnlyMatches.length === 1 && domainOnlyMatches[0]) {
            mergedPrevious = domainOnlyMatches[0];
            replacedId = domainOnlyMatches[0].id;
          }
        } else if (normalizedDomain !== null) {
          const existingWithTabId = [...result.values()].filter(
            (entry) =>
              entry.threadId === key &&
              entry.runId === runId &&
              entry.kind === "browser" &&
              entry.tabId !== undefined &&
              normalizeBrowserDomain(entry.target) === normalizedDomain,
          );
          if (existingWithTabId.length === 1 && existingWithTabId[0]) {
            resolvedTabId = existingWithTabId[0].tabId;
            mergedPrevious = existingWithTabId[0];
          }
        }
      }
      const id =
        target.kind === "tab" && resolvedTabId
          ? JSON.stringify([key, card.activeRunId, "tab", resolvedTabId])
          : JSON.stringify([key, card.activeRunId, target.kind, resolvedBundleId ?? target.label, resolvedTabId ?? ""]);
      const previous = result.get(id) ?? mergedPrevious;
      const fallbackImage =
        image ??
        previous?.imageRef ??
        (resolvedTabId ? latestImages.get(JSON.stringify(["tab-id", resolvedTabId])) : undefined) ??
        latestImages.get(JSON.stringify([target.kind, resolvedBundleId ?? target.label])) ??
        latestImages.get(JSON.stringify([target.kind, target.label]));
      const effectiveStatus: PreviewCard["status"] = openHandoff
        ? "waiting"
        : status === "working" || previous?.status === "working"
          ? "working"
          : status;
      const finalTabId = resolvedTabId ?? previous?.tabId;
      const finalRuntimeTabId = explicitRuntimeTabId ?? previous?.runtimeTabId;
      // The engine of the latest finished cell on this tab; a running cell keeps the one it had.
      const engine = target.kind === "tab" ? (engineInfo?.engine ?? previous?.engine) : undefined;
      const engineChoice = target.kind === "tab" ? (engineInfo ? engineInfo.choice ?? undefined : previous?.engineChoice) : undefined;
      const isPopupTab = target.kind === "tab" && Boolean(finalTabId?.includes(":popup:"));
      const keepLive =
        target.kind === "app" || (lingering && Boolean(finalTabId))
          ? true
          : effectiveStatus !== "stopped" || (Boolean(finalTabId) && !isPopupTab);
      setCardPreservingOrder(result, replacedId, id, {
        id,
        threadId: key,
        target: target.label,
        thread: card.title,
        status: effectiveStatus,
        keepLive,
        kind: target.kind === "tab" ? "browser" : "desktop",
        runId,
        ...(resolvedBundleId ? { bundleId: resolvedBundleId } : {}),
        ...(fallbackImage ? { imageRef: fallbackImage } : {}),
        ...(finalTabId ? { tabId: finalTabId } : {}),
        ...(finalRuntimeTabId ? { runtimeTabId: finalRuntimeTabId } : {}),
        ...(handoffReason ? { handoffReason } : {}),
        ...(machine ? { machine } : {}),
        ...(engine ? { engine } : {}),
        ...(engineChoice ? { engineChoice } : {}),
      });
    };
    for (const line of view.lines) {
      if (line.type !== "item.completed" || line.runId !== card.activeRunId || !isKnownTurnItem(line.item)) continue;
      const item = line.item;
      if (item.type !== "dynamic_tool" || !item.toolName || !SCREEN_TOOL.test(item.toolName)) continue;
      const age = now - Date.parse(item.completedAt ?? line.at);
      const targetList = item.outputMeta?.screenRun?.targets ?? [];
      const cellImages = images.get(item.id)?.images ?? [];
      const normalizedTabIds = targetList.map((t) =>
        t.kind === "tab" && t.tabId ? (extractRuntimeTabId(t.tabId) ?? t.tabId) : undefined,
      );
      const popupIndices = normalizedTabIds.reduce<number[]>((acc, tid, idx) => {
        if (tid?.includes(":popup:")) acc.push(idx);
        return acc;
      }, []);
      const singlePopupIndex = popupIndices.length === 1 ? popupIndices[0] : undefined;
      const singlePopupTabId = singlePopupIndex !== undefined ? normalizedTabIds[singlePopupIndex] : undefined;
      const singlePopupParentId =
        singlePopupTabId !== undefined
          ? singlePopupTabId.slice(0, singlePopupTabId.indexOf(":popup:"))
          : undefined;
      const isOpenerAndSinglePopupCell =
        singlePopupIndex !== undefined &&
        singlePopupParentId !== undefined &&
        targetList.every(
          (t, idx) =>
            idx === singlePopupIndex ||
            (t.kind === "tab" &&
              (normalizedTabIds[idx] === singlePopupParentId || normalizedTabIds[idx] === undefined)),
        );
      for (let idx = 0; idx < targetList.length; idx += 1) {
        const target = targetList[idx];
        if (!target) continue;
        let image: ScreenCellImageRef | undefined;
        if (cellImages.length > 0) {
          if (targetList.length === 1) {
            image = cellImages.at(-1);
          } else if (isOpenerAndSinglePopupCell && idx === singlePopupIndex) {
            image = cellImages.at(-1);
          }
        }
        if (image) {
          if (target.kind === "tab" && target.tabId) {
            const normTab = normalizedTabIds[idx] ?? target.tabId;
            latestImages.set(JSON.stringify(["tab-id", normTab]), image);
          }
          latestImages.set(JSON.stringify([target.kind, target.bundleId ?? target.label]), image);
          latestImages.set(JSON.stringify([target.kind, target.label]), image);
        }
        // Completed cells retain a dimmed post-step preview ("stopped" unless waiting on handoff)
        // rather than falsely claiming the agent is still "working" on that surface.
        if (Number.isFinite(age) && age >= 0 && age <= RECENT_MS) {
          add(target, image, target.tabId, "stopped", age <= CELL_END_LINGER_MS, engines.get(item.id));
        }
      }
    }
    const unresolvedRunningIds: string[] = [];
    for (const item of Object.values(view.running)) {
      if (!isKnownTurnItem(item) || item.type !== "dynamic_tool" || !item.toolName || !SCREEN_TOOL.test(item.toolName)) continue;
      const running = item.outputMeta?.screenRun?.targets ?? [];
      const identified = running.filter((target) => (target.kind === "app" || target.kind === "tab") && target.label);
      for (const target of identified) {
        add(
          target,
          (target.kind === "tab" && target.tabId
            ? latestImages.get(JSON.stringify(["tab-id", extractRuntimeTabId(target.tabId) ?? target.tabId]))
            : undefined) ??
            latestImages.get(JSON.stringify([target.kind, target.bundleId ?? target.label])) ??
            latestImages.get(JSON.stringify([target.kind, target.label])),
          target.tabId,
          "working",
        );
      }
      if (!identified.length) unresolvedRunningIds.push(item.id);
    }
    // DF-501: suppress "unresolved" fallback card whenever this thread & run already has a resolved
    // desktop or browser card, and emit at most one unresolved placeholder when no target is known yet.
    const hasResolvedForRun = [...result.values()].some(
      (entry) =>
        entry.threadId === key &&
        entry.runId === runId &&
        (entry.kind === "desktop" || entry.kind === "browser"),
    );
    const firstUnresolvedId = unresolvedRunningIds[0];
    if (!hasResolvedForRun && firstUnresolvedId !== undefined && !machine) {
      const id = JSON.stringify([key, card.activeRunId, "unresolved", firstUnresolvedId]);
      result.set(id, {
        id,
        threadId: key,
        target: "",
        thread: card.title,
        status: openHandoff ? "waiting" : "working",
        kind: "unresolved",
        runId,
        ...(handoffReason ? { handoffReason } : {}),
      });
    }
    // Cursor target IDs do not carry an authoritative kind or call identity. Only
    // enrich an already identified browser card or update live status; never resolve a running call from it.
    for (const cursor of cursors) {
      if (cursor.threadId !== key || cursor.runId !== card.activeRunId || cursor.phase === "hidden" || cursor.phase === "resting") continue;
      if (isPhoneCursorTargetId(cursor.targetId)) continue;
      if (!isBrowserTabCursorTargetId(cursor.targetId)) {
        const nextStatus: PreviewCard["status"] =
          openHandoff || cursor.needsYou ? "waiting" : "working";
        for (const entry of result.values()) {
          if (entry.threadId === key && entry.runId === runId && entry.kind === "desktop") {
            result.set(entry.id, { ...entry, status: nextStatus });
          }
        }
        continue;
      }
      const tabId = extractBrowserTabIdFromCursorTargetId(cursor.targetId);
      const runtimeTabId = extractRuntimeTabId(cursor.targetId) !== null ? cursor.targetId : undefined;
      if (!tabId) continue;
      const parts = cursor.label?.replace(/^GOAT\s*[·—-]\s*/i, "").split(/\s*·\s*/);
      const label = parts && parts.length > 1 ? parts[0] : undefined;
      const normalizedCursorLabel = normalizeBrowserDomain(label);
      const browserCards = [...result.values()].filter((entry) => entry.threadId === key && entry.kind === "browser");
      const byTabId = browserCards.filter((entry) => entry.tabId === tabId);
      const byLabel = normalizedCursorLabel
        ? browserCards.filter((entry) => !entry.tabId && normalizeBrowserDomain(entry.target) === normalizedCursorLabel)
        : [];
      const singleBrowserCard = browserCards.length === 1 ? browserCards[0] : undefined;
      const matched =
        byTabId.length === 1
          ? byTabId
          : byLabel.length === 1
            ? byLabel
            : singleBrowserCard && !singleBrowserCard.tabId && (!label || !label.includes("."))
              ? [singleBrowserCard]
              : [];
      const found = matched.length === 1 ? matched[0] : undefined;
      if (found) {
        result.set(found.id, {
          ...found,
          tabId,
          ...(runtimeTabId ? { runtimeTabId } : {}),
          status: openHandoff || cursor.needsYou ? "waiting" : "working",
          keepLive: true,
        });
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
  return hasActiveScreenControl(state, cursors, "app");
}

/** The browser twin of {@link hasActiveDesktopControl}: an agent is driving a built-in browser tab. */
export function hasActiveBrowserControl(state: SessionState, cursors: readonly Cursor[]): boolean {
  return hasActiveScreenControl(state, cursors, "tab");
}

function hasActiveScreenControl(state: SessionState, cursors: readonly Cursor[], kind: "app" | "tab"): boolean {
  for (const cursor of cursors) {
    const card = state.cards[cursor.threadId];
    if (
      card &&
      card.activeRunId === cursor.runId &&
      card.archivedAt === null &&
      !card.fenced &&
      !card.machine &&
      !cursor.needsYou &&
      !isPhoneCursorTargetId(cursor.targetId) &&
      isBrowserTabCursorTargetId(cursor.targetId) === (kind === "tab") &&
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
      if (targets.some((target) => target.kind === kind)) return true;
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
  // change (card changes, streamed text). The preview stack observes active local cards and their views.
  const [project] = useState(createActiveProjection);
  const readActive = () => project(read());
  const active = useSyncExternalStore(subscribe, trackPreviewExpiry ? readActive : readNoActive);
  const [cursors, setCursors] = useState<readonly Cursor[]>([]);
  const sessions = useAgentBrowserSessions((state) => (trackPreviewExpiry ? state.sessions : EMPTY_SESSIONS));
  const closedTabs = useAgentBrowserSessions((state) => (trackPreviewExpiry ? state.closedTabs : EMPTY_CLOSED_TABS));
  const [, tick] = useReducer((n: number) => n + 1, 0);
  const activeIds = useSyncExternalStore(subscribe, () => readActive().ids);
  const activeRuns = useSyncExternalStore(subscribe, () => readActive().runs);
  const stopped = useSyncExternalStore(subscribe, () => read().computerUseState?.emergencyStopped === true);
  const desktopControl = useSyncExternalStore(subscribe, () => hasActiveDesktopControl(readActive().state, cursors));
  const browserControl = useSyncExternalStore(subscribe, () => hasActiveBrowserControl(readActive().state, cursors));
  // Preview expiry reads the clock on every render, as before this hook compiled.
  const now = useRenderPhase(() => Date.now());
  let expiry = Infinity;
  if (trackPreviewExpiry) for (const card of active.cards) {
    if (!card.activeRunId || card.archivedAt !== null || card.fenced) continue;
    for (const line of active.state.threads[threadKey(card.id, card.machine)]?.lines ?? []) {
      if (line.type !== "item.completed" || line.runId !== card.activeRunId || !isKnownTurnItem(line.item)) continue;
      const item = line.item;
      if (item.type !== "dynamic_tool" || !item.toolName || !SCREEN_TOOL.test(item.toolName)) continue;
      if (!item.outputMeta?.screenRun?.targets?.some((target) => (target.kind === "app" || target.kind === "tab") && target.label)) continue;
      const at = Date.parse(item.completedAt ?? line.at);
      if (Number.isFinite(at)) {
        // Only a scoped browser tab lingers on its live picture; app cards always keep it.
        const lingers = item.outputMeta.screenRun.targets.some((target) => target.kind === "tab" && Boolean(target.tabId));
        if (at > now && at - now <= RECENT_MS) expiry = Math.min(expiry, at);
        else if (lingers && at <= now && at + CELL_END_LINGER_MS >= now) expiry = Math.min(expiry, at + CELL_END_LINGER_MS + 1);
        else if (at <= now && at + RECENT_MS >= now) expiry = Math.min(expiry, at + RECENT_MS + 1);
      }
    }
  }
  // Per-thread watches: only a thread whose run started or ended is watched or released. Releasing them all on every change
  // evicted most of their transcripts (closed threads are kept for a few only), and the host sent them again in full.
  const watches = useRef(new Map<string, () => void>());
  useEffect(() => {
    if (!client) return;
    const held = watches.current;
    const wanted = new Set(activeIds ? activeIds.split("\0") : []);
    for (const [id, stop] of held) {
      if (wanted.has(id)) continue;
      held.delete(id);
      stop();
    }
    for (const id of wanted) if (!held.has(id)) held.set(id, client.watchThread(id));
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
    const held = watches.current;
    return () => {
      off();
      reset();
      // Unmounted, or another client: its watches are taken again above.
      for (const stop of held.values()) stop();
      held.clear();
    };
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
  const isClosedBrowserTabCard = (threadId: string | undefined, tabId: string | undefined): boolean => {
    if (!tabId) return false;
    if (isAgentBrowserTabClosed(closedTabs, threadId, tabId)) return true;
    const popupIndex = tabId.indexOf(":popup:");
    if (popupIndex > 0) {
      const parentTabId = tabId.slice(0, popupIndex);
      if (isAgentBrowserTabClosed(closedTabs, threadId, parentTabId)) return true;
    }
    for (const key of Object.keys(closedTabs)) {
      const sep = key.indexOf("\0");
      const keyThread = sep > 0 ? key.slice(0, sep) : undefined;
      const keyId = sep > 0 ? key.slice(sep + 1) : key;
      if (keyThread && threadId && keyThread !== threadId) continue;
      if (extractRuntimeTabId(keyId) === tabId) return true;
    }
    return false;
  };
  const cards = trackPreviewExpiry
    ? collectComputerUseSessions(active.state, cursors, now).filter(
        (card) => !(card.kind === "browser" && card.tabId && isClosedBrowserTabCard(card.threadId, card.tabId)),
      )
    : [];
  if (trackPreviewExpiry) {
    const eligibleSessions: Array<{ readonly session: AgentBrowserSession; readonly thread: Card; readonly target: string; readonly domain: string | null }> = [];
    for (const session of Object.values(sessions)) {
      if (session.environmentId !== GOAT2_ENVIRONMENT_ID || threadKeyParts(session.threadId)) continue;
      const thread = active.state.cards[session.threadId];
      if (!thread?.activeRunId || thread.archivedAt !== null || thread.fenced || thread.machine) continue;
      const target = displayBrowserTarget(session.url);
      eligibleSessions.push({ session, thread, target, domain: normalizeBrowserDomain(session.url ?? target) });
    }
    for (const { session, thread, target, domain } of eligibleSessions) {
      const normalizedSessionTabId = extractRuntimeTabId(session.tabId) ?? session.tabId;
      const normalizedSessionRuntimeTabId = extractRuntimeTabId(session.runtimeTabId) ?? session.runtimeTabId;
      const sameDomainCount =
        domain === null
          ? 0
          : eligibleSessions.filter((entry) => entry.session.threadId === session.threadId && entry.domain === domain).length;
      const existingByTabId = cards.find(
        (card) =>
          card.threadId === session.threadId &&
          card.kind === "browser" &&
          (card.tabId === session.tabId ||
            card.tabId === session.runtimeTabId ||
            card.tabId === normalizedSessionTabId ||
            card.tabId === normalizedSessionRuntimeTabId),
      );
      const existingByUniqueDomain =
        !existingByTabId && domain !== null && sameDomainCount === 1
          ? cards.find(
              (card) =>
                card.threadId === session.threadId &&
                card.kind === "browser" &&
                !card.tabId &&
                normalizeBrowserDomain(card.target) === domain,
            )
          : undefined;
      const existing = existingByTabId ?? existingByUniqueDomain;
      if (existing) {
        const index = cards.indexOf(existing);
        cards[index] = {
          ...existing,
          target: session.url ? target : existing.target,
          tabId: normalizedSessionTabId,
          runtimeTabId: session.runtimeTabId,
          status: existing.status === "waiting" ? "waiting" : "working",
          keepLive: true,
        };
      } else {
        cards.push({
          id: JSON.stringify([session.threadId, "tab", session.runtimeTabId]),
          threadId: session.threadId,
          target,
          thread: thread.title,
          status: "working",
          kind: "browser",
          tabId: normalizedSessionTabId,
          runtimeTabId: session.runtimeTabId,
        });
      }
      // Suppress redundant domain-only screen_run browser cards matching an unambiguous live tab,
      // and suppress any unresolved fallback placeholder once a live browser session exists.
      for (let i = cards.length - 1; i >= 0; i -= 1) {
        const candidate = cards[i];
        if (!candidate || candidate.threadId !== session.threadId) continue;
        if (candidate.kind === "unresolved") {
          cards.splice(i, 1);
          continue;
        }
        if (
          candidate.kind === "browser" &&
          !candidate.tabId &&
          domain !== null &&
          sameDomainCount === 1 &&
          normalizeBrowserDomain(candidate.target) === domain
        ) {
          cards.splice(i, 1);
        }
      }
    }
    // UI-BR-1: bind open :popup:<n> cards whose opener tab has a live browser session so they keep
    // their scoped live preview / imageRef instead of stalling on a blank grey globe until closed.
    const liveOpenerTabsByThread = new Map<string, Set<string>>();
    for (const { session } of eligibleSessions) {
      let openTabs = liveOpenerTabsByThread.get(session.threadId);
      if (!openTabs) {
        openTabs = new Set<string>();
        liveOpenerTabsByThread.set(session.threadId, openTabs);
      }
      openTabs.add(session.tabId);
      const normTab = extractRuntimeTabId(session.tabId);
      if (normTab) openTabs.add(normTab);
      const normRuntime = extractRuntimeTabId(session.runtimeTabId);
      if (normRuntime) openTabs.add(normRuntime);
    }
    for (let i = 0; i < cards.length; i += 1) {
      const candidate = cards[i];
      if (!candidate || candidate.kind !== "browser" || !candidate.threadId || !candidate.tabId) continue;
      const popupIndex = candidate.tabId.indexOf(":popup:");
      if (popupIndex <= 0 || candidate.keepLive === true) continue;
      if (isClosedBrowserTabCard(candidate.threadId, candidate.tabId)) continue;
      const parentTabId = candidate.tabId.slice(0, popupIndex);
      if (liveOpenerTabsByThread.get(candidate.threadId)?.has(parentTabId)) {
        cards[i] = { ...candidate, keepLive: true };
      }
    }
    // Suppress ghost completed browser cards without a tabId when this thread already has
    // authoritative browser session state (live sessions or closed tabs).
    const authoritativeBrowserThreads = new Set<string>();
    for (const entry of eligibleSessions) {
      authoritativeBrowserThreads.add(entry.session.threadId);
    }
    for (const key of Object.keys(closedTabs)) {
      const sep = key.indexOf("\0");
      if (sep > 0) authoritativeBrowserThreads.add(key.slice(0, sep));
    }
    if (authoritativeBrowserThreads.size > 0) {
      for (let i = cards.length - 1; i >= 0; i -= 1) {
        const candidate = cards[i];
        if (
          candidate &&
          candidate.kind === "browser" &&
          candidate.status === "stopped" &&
          !candidate.tabId &&
          candidate.threadId &&
          authoritativeBrowserThreads.has(candidate.threadId)
        ) {
          cards.splice(i, 1);
        }
      }
    }
    // UI-BR-2: preserve stable PiP card ordering purely from earliest run line appearance and
    // live browser session open order (no render-phase ref mutation).
    const firstSeenLine = buildFirstSeenLineIndices(active.state);
    const sessionOrder = new Map<string, number>();
    for (let i = 0; i < eligibleSessions.length; i += 1) {
      const entry = eligibleSessions[i];
      if (!entry) continue;
      const normTabId = extractRuntimeTabId(entry.session.tabId) ?? entry.session.tabId;
      sessionOrder.set(`browser-tab:${entry.session.threadId}:${normTabId}`, i);
    }
    const indexed = cards.map((card, originalIndex) => {
      const key = stableCardOrderKey(card);
      return {
        card,
        originalIndex,
        lineRank: firstSeenLine.get(key) ?? Number.POSITIVE_INFINITY,
        sessionRank: sessionOrder.get(key) ?? Number.POSITIVE_INFINITY,
      };
    });
    indexed.sort(
      (a, b) =>
        a.lineRank - b.lineRank || a.sessionRank - b.sessionRank || a.originalIndex - b.originalIndex,
    );
    for (let i = 0; i < indexed.length; i += 1) {
      const entry = indexed[i];
      if (entry) cards[i] = entry.card;
    }
  }
  const desktopActive = !stopped && desktopControl;
  const browserActive = !stopped && browserControl;
  return { cards, desktopActive, browserActive, stopped, client };
}
