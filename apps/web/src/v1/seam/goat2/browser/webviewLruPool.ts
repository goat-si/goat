// Deterministic LRU live <webview> pool for GOAT 2 built-in browser tabs.
// Caps concurrent live Electron guest webviews to MAX_LIVE_WEBVIEWS while unconditionally
// protecting visible, agent-attached, recording, capture-active, and PiP tabs from eviction.
import { parseScopedThreadKey } from "@goat/client-runtime/environment";
import type { DesktopPreviewFavicon, PreviewSessionSnapshot } from "@goat/contracts";
import { create } from "zustand";

import { readActiveBrowserRecordingTabIds } from "../../../browser/browserRecording";
import {
  type BrowserSurfaceContentPresentation,
  useBrowserSurfaceStore,
} from "../../../browser/browserSurfaceStore";
import { previewRuntimeTabId } from "../../../browser/previewRuntimeTabId";
import { selectThreadRightPanelState, useRightPanelStore } from "../../../rightPanelStore";
import {
  applyPreviewDesktopState,
  type DesktopPreviewOverlay,
  type Goat2BrowserTab,
  useGoat2BrowserTabsStore,
} from "../../previewStateStore";
import {
  isSensitivePreviewUrl,
  spaceThumbnailKey,
  type SpaceThumbnailEntry,
  useSpaceThumbnailStore,
} from "../preview/spacePreviewModel";
import {
  type AgentCursorStoreState,
  selectAgentCursorForTab,
  useAgentCursorStore,
} from "./agentCursorStore";

/** Maximum number of live <webview> guests kept resident (active tab + 2 MRU idle tabs). */
export const MAX_LIVE_WEBVIEWS = 3;

/** Captured metadata for an LRU-evicted browser tab so it can render a calm restore surface and remount cleanly. */
export interface SuspendedWebviewSnapshot {
  readonly runtimeTabId: string;
  readonly tabId: string;
  readonly threadId: string;
  readonly url: string | null;
  readonly title: string | null;
  readonly favicon: DesktopPreviewFavicon | null;
  readonly thumbnailDataUrl: string | null;
  readonly isPrivate: boolean;
  readonly scrollLeft: number;
  readonly scrollTop: number;
  readonly suspendedAt: number;
}

/** Input descriptor evaluated by the pure LRU pool partitioner. */
export interface WebviewLruCandidate {
  readonly runtimeTabId: string;
  readonly lastUsedSeq: number;
  readonly isVisible: boolean;
  readonly isAgentAttached: boolean;
  readonly isRecording: boolean;
  readonly hasBackgroundActivity: boolean;
  readonly isPictureInPicture: boolean;
  readonly isRestoring?: boolean;
}

/** Deterministic result of partitioning live webview candidates against the live budget. */
export interface WebviewLruPartition {
  readonly protectedRuntimeTabIds: ReadonlyArray<string>;
  readonly keptIdleRuntimeTabIds: ReadonlyArray<string>;
  readonly liveRuntimeTabIds: ReadonlyArray<string>;
  readonly evictedRuntimeTabIds: ReadonlyArray<string>;
}

/** Returns true when a live tab must never be evicted by the LRU pool. */
export function isWebviewLruCandidateProtected(candidate: WebviewLruCandidate): boolean {
  return (
    candidate.isVisible ||
    candidate.isAgentAttached ||
    candidate.isRecording ||
    candidate.hasBackgroundActivity ||
    candidate.isPictureInPicture ||
    candidate.isRestoring === true
  );
}

/**
 * Pure, deterministic LRU partitioner:
 * - Protected tabs (visible, agent-attached, recording, capture-active, PiP) always stay live,
 *   even if more than `maxLive` protected tabs exist simultaneously.
 * - Remaining idle capacity `Math.max(0, maxLive - protectedCount)` keeps the highest `lastUsedSeq`
 *   idle tabs resident.
 * - All other idle tabs are returned in `evictedRuntimeTabIds`.
 */
export function partitionWebviewLruPool(
  candidates: ReadonlyArray<WebviewLruCandidate>,
  maxLive = MAX_LIVE_WEBVIEWS,
): WebviewLruPartition {
  const effectiveMaxLive = Math.max(0, Math.floor(maxLive));
  const protectedTabs: WebviewLruCandidate[] = [];
  const idleTabs: WebviewLruCandidate[] = [];

  for (const candidate of candidates) {
    if (isWebviewLruCandidateProtected(candidate)) {
      protectedTabs.push(candidate);
    } else {
      idleTabs.push(candidate);
    }
  }

  idleTabs.sort((left, right) => {
    if (left.lastUsedSeq !== right.lastUsedSeq) return right.lastUsedSeq - left.lastUsedSeq;
    return left.runtimeTabId < right.runtimeTabId
      ? -1
      : left.runtimeTabId > right.runtimeTabId
        ? 1
        : 0;
  });

  const idleBudget = Math.max(0, effectiveMaxLive - protectedTabs.length);
  const protectedRuntimeTabIds = protectedTabs.map((candidate) => candidate.runtimeTabId);
  const keptIdleRuntimeTabIds = idleTabs.slice(0, idleBudget).map((candidate) => candidate.runtimeTabId);
  const evictedRuntimeTabIds = idleTabs.slice(idleBudget).map((candidate) => candidate.runtimeTabId);

  return {
    protectedRuntimeTabIds,
    keptIdleRuntimeTabIds,
    liveRuntimeTabIds: [...protectedRuntimeTabIds, ...keptIdleRuntimeTabIds],
    evictedRuntimeTabIds,
  };
}

/** Belt-and-suspenders detection for active agent/CUA attachment on a browser tab. */
export function isTabAgentAttached(input: {
  readonly threadId: string;
  readonly tabId: string;
  readonly runtimeTabId: string;
  readonly desktopOverlay: DesktopPreviewOverlay | null;
  readonly agentCursorsByThreadId: AgentCursorStoreState["byThreadId"];
  readonly agentPinnedTabIds: ReadonlySet<string>;
}): boolean {
  if (input.desktopOverlay?.controller === "agent") return true;
  if (input.agentPinnedTabIds.has(input.runtimeTabId)) return true;
  return (
    selectAgentCursorForTab(
      input.agentCursorsByThreadId,
      input.threadId,
      input.tabId,
      input.runtimeTabId,
    ).snapshot !== null
  );
}

/** Captures an eviction snapshot with redacted thumbnails for private or sensitive URLs. */
export function buildSuspendedWebviewSnapshot(input: {
  readonly threadId: string;
  readonly tab: Goat2BrowserTab;
  readonly runtimeTabId: string;
  readonly desktopOverlay: DesktopPreviewOverlay | null;
  readonly contentPresentation: BrowserSurfaceContentPresentation | null;
  readonly thumbnailsByKey: Readonly<Record<string, SpaceThumbnailEntry>>;
  readonly privateByKey: Readonly<Record<string, true>>;
  readonly now?: number;
}): SuspendedWebviewSnapshot {
  const { threadId, tab, runtimeTabId, desktopOverlay, contentPresentation, thumbnailsByKey, privateByKey } = input;
  const page = desktopOverlay && desktopOverlay.navStatus._tag !== "Idle" ? desktopOverlay.navStatus : null;
  const url = page?.url ?? tab.url ?? null;
  const liveTitle = page && page.title.trim().length > 0 ? page.title : null;
  const title = liveTitle ?? tab.title ?? null;
  const favicon = desktopOverlay?.favicon ?? tab.favicon ?? null;

  const tabThumbKey = spaceThumbnailKey(threadId, tab.tabId);
  const nullThumbKey = spaceThumbnailKey(threadId, null);
  const isPrivate =
    (url !== null && isSensitivePreviewUrl(url)) ||
    privateByKey[tabThumbKey] === true ||
    privateByKey[nullThumbKey] === true;
  const thumbnailDataUrl =
    isPrivate || url === null
      ? null
      : (thumbnailsByKey[tabThumbKey]?.dataUrl ?? thumbnailsByKey[nullThumbKey]?.dataUrl ?? null);

  return {
    runtimeTabId,
    tabId: tab.tabId,
    threadId,
    url,
    title,
    favicon,
    thumbnailDataUrl,
    isPrivate,
    scrollLeft: contentPresentation?.scrollLeft ?? 0,
    scrollTop: contentPresentation?.scrollTop ?? 0,
    suspendedAt: input.now ?? Date.now(),
  };
}

export interface WebviewLruPoolState {
  readonly liveTabIds: ReadonlySet<string>;
  readonly lastUsedSeqByTabId: Readonly<Record<string, number>>;
  readonly agentPinnedTabIds: ReadonlySet<string>;
  readonly suspendedByRuntimeTabId: Readonly<Record<string, SuspendedWebviewSnapshot>>;
  readonly restoringByRuntimeTabId: Readonly<Record<string, SuspendedWebviewSnapshot>>;
  readonly mountGenerationByTabId: Readonly<Record<string, number>>;
  readonly touchTab: (runtimeTabId: string, options?: { readonly pinAgent?: boolean }) => void;
  readonly setAgentPinned: (runtimeTabId: string, pinned: boolean) => void;
  readonly suspendTabs: (snapshots: ReadonlyArray<SuspendedWebviewSnapshot>) => void;
  readonly clearRestoring: (runtimeTabId: string) => void;
  readonly restoreSuspendedTab: (runtimeTabId: string, overrideUrl?: string) => void;
  readonly forgetTabs: (runtimeTabIds: ReadonlyArray<string>) => void;
}

let nextUseSeq = 0;

function allocateUseSeq(): number {
  nextUseSeq += 1;
  return nextUseSeq;
}

export const useWebviewLruPoolStore = create<WebviewLruPoolState>()((set) => ({
  liveTabIds: new Set<string>(),
  lastUsedSeqByTabId: {},
  agentPinnedTabIds: new Set<string>(),
  suspendedByRuntimeTabId: {},
  restoringByRuntimeTabId: {},
  mountGenerationByTabId: {},

  touchTab: (runtimeTabId, options) => {
    const seq = allocateUseSeq();
    set((state) => {
      const liveTabIds = state.liveTabIds.has(runtimeTabId)
        ? state.liveTabIds
        : new Set([...state.liveTabIds, runtimeTabId]);

      let agentPinnedTabIds = state.agentPinnedTabIds;
      if (options?.pinAgent === true && !agentPinnedTabIds.has(runtimeTabId)) {
        agentPinnedTabIds = new Set([...agentPinnedTabIds, runtimeTabId]);
      } else if (options?.pinAgent === false && agentPinnedTabIds.has(runtimeTabId)) {
        const nextPinned = new Set(agentPinnedTabIds);
        nextPinned.delete(runtimeTabId);
        agentPinnedTabIds = nextPinned;
      }

      const suspended = state.suspendedByRuntimeTabId[runtimeTabId];
      let suspendedByRuntimeTabId = state.suspendedByRuntimeTabId;
      let restoringByRuntimeTabId = state.restoringByRuntimeTabId;
      let mountGenerationByTabId = state.mountGenerationByTabId;
      if (suspended !== undefined) {
        const nextSuspended = { ...state.suspendedByRuntimeTabId };
        delete nextSuspended[runtimeTabId];
        suspendedByRuntimeTabId = nextSuspended;
        restoringByRuntimeTabId = {
          ...state.restoringByRuntimeTabId,
          [runtimeTabId]: suspended,
        };
        mountGenerationByTabId = {
          ...state.mountGenerationByTabId,
          [runtimeTabId]: (state.mountGenerationByTabId[runtimeTabId] ?? 0) + 1,
        };
      }

      return {
        liveTabIds,
        lastUsedSeqByTabId: {
          ...state.lastUsedSeqByTabId,
          [runtimeTabId]: seq,
        },
        agentPinnedTabIds,
        suspendedByRuntimeTabId,
        restoringByRuntimeTabId,
        mountGenerationByTabId,
      };
    });
  },

  setAgentPinned: (runtimeTabId, pinned) => {
    set((state) => {
      const hasPinned = state.agentPinnedTabIds.has(runtimeTabId);
      if (pinned === hasPinned) return state;
      const nextPinned = new Set(state.agentPinnedTabIds);
      if (pinned) nextPinned.add(runtimeTabId);
      else nextPinned.delete(runtimeTabId);
      return { agentPinnedTabIds: nextPinned };
    });
  },

  suspendTabs: (snapshots) => {
    if (snapshots.length === 0) return;
    set((state) => {
      const nextLive = new Set(state.liveTabIds);
      const nextSuspended = { ...state.suspendedByRuntimeTabId };
      let nextRestoring = state.restoringByRuntimeTabId;
      let restoringChanged = false;

      for (const snapshot of snapshots) {
        nextLive.delete(snapshot.runtimeTabId);
        nextSuspended[snapshot.runtimeTabId] = snapshot;
        if (snapshot.runtimeTabId in nextRestoring) {
          if (!restoringChanged) {
            nextRestoring = { ...nextRestoring };
            restoringChanged = true;
          }
          delete (nextRestoring as Record<string, SuspendedWebviewSnapshot>)[snapshot.runtimeTabId];
        }
      }

      return {
        liveTabIds: nextLive,
        suspendedByRuntimeTabId: nextSuspended,
        ...(restoringChanged ? { restoringByRuntimeTabId: nextRestoring } : {}),
      };
    });
  },

  clearRestoring: (runtimeTabId) => {
    set((state) => {
      if (!(runtimeTabId in state.restoringByRuntimeTabId)) return state;
      const nextRestoring = { ...state.restoringByRuntimeTabId };
      delete nextRestoring[runtimeTabId];
      return { restoringByRuntimeTabId: nextRestoring };
    });
  },

  restoreSuspendedTab: (runtimeTabId, overrideUrl) => {
    const seq = allocateUseSeq();
    set((state) => {
      const liveTabIds = state.liveTabIds.has(runtimeTabId)
        ? state.liveTabIds
        : new Set([...state.liveTabIds, runtimeTabId]);
      const suspended = state.suspendedByRuntimeTabId[runtimeTabId];
      const existingRestoring = state.restoringByRuntimeTabId[runtimeTabId];
      let suspendedByRuntimeTabId = state.suspendedByRuntimeTabId;
      let restoringByRuntimeTabId = state.restoringByRuntimeTabId;
      let shouldBumpMountGeneration = false;

      const applyOverrideUrl = (
        base: SuspendedWebviewSnapshot,
        nextUrl: string | undefined,
      ): SuspendedWebviewSnapshot => {
        if (nextUrl === undefined || nextUrl === base.url) return base;
        return {
          ...base,
          url: nextUrl,
          title: null,
          favicon: null,
          thumbnailDataUrl: null,
          isPrivate: isSensitivePreviewUrl(nextUrl),
          scrollLeft: 0,
          scrollTop: 0,
        };
      };

      if (suspended !== undefined) {
        const nextSuspended = { ...state.suspendedByRuntimeTabId };
        delete nextSuspended[runtimeTabId];
        suspendedByRuntimeTabId = nextSuspended;
        const promoted = applyOverrideUrl(suspended, overrideUrl);
        restoringByRuntimeTabId = {
          ...state.restoringByRuntimeTabId,
          [runtimeTabId]: promoted,
        };
        shouldBumpMountGeneration = true;
      } else if (existingRestoring !== undefined) {
        if (overrideUrl !== undefined) {
          restoringByRuntimeTabId = {
            ...state.restoringByRuntimeTabId,
            [runtimeTabId]: applyOverrideUrl(existingRestoring, overrideUrl),
          };
        }
        shouldBumpMountGeneration = true;
      } else if (overrideUrl !== undefined) {
        shouldBumpMountGeneration = true;
      }

      const mountGenerationByTabId = shouldBumpMountGeneration
        ? {
            ...state.mountGenerationByTabId,
            [runtimeTabId]: (state.mountGenerationByTabId[runtimeTabId] ?? 0) + 1,
          }
        : state.mountGenerationByTabId;

      return {
        liveTabIds,
        lastUsedSeqByTabId: {
          ...state.lastUsedSeqByTabId,
          [runtimeTabId]: seq,
        },
        suspendedByRuntimeTabId,
        restoringByRuntimeTabId,
        mountGenerationByTabId,
      };
    });
  },

  forgetTabs: (runtimeTabIds) => {
    if (runtimeTabIds.length === 0) return;
    set((state) => {
      let changed = false;
      const nextLive = new Set(state.liveTabIds);
      const nextPinned = new Set(state.agentPinnedTabIds);
      const nextSeq = { ...state.lastUsedSeqByTabId };
      const nextSuspended = { ...state.suspendedByRuntimeTabId };
      const nextRestoring = { ...state.restoringByRuntimeTabId };
      const nextMountGeneration = { ...state.mountGenerationByTabId };

      for (const runtimeTabId of runtimeTabIds) {
        if (nextLive.delete(runtimeTabId)) changed = true;
        if (nextPinned.delete(runtimeTabId)) changed = true;
        if (runtimeTabId in nextSeq) {
          delete nextSeq[runtimeTabId];
          changed = true;
        }
        if (runtimeTabId in nextSuspended) {
          delete nextSuspended[runtimeTabId];
          changed = true;
        }
        if (runtimeTabId in nextRestoring) {
          delete nextRestoring[runtimeTabId];
          changed = true;
        }
        if (runtimeTabId in nextMountGeneration) {
          delete nextMountGeneration[runtimeTabId];
          changed = true;
        }
      }

      if (!changed) return state;
      return {
        liveTabIds: nextLive,
        lastUsedSeqByTabId: nextSeq,
        agentPinnedTabIds: nextPinned,
        suspendedByRuntimeTabId: nextSuspended,
        restoringByRuntimeTabId: nextRestoring,
        mountGenerationByTabId: nextMountGeneration,
      };
    });
  },
}));

/** Resets all LRU pool store state and monotonic sequence counter for deterministic tests. */
export function resetWebviewLruPoolForTests(): void {
  nextUseSeq = 0;
  useWebviewLruPoolStore.setState({
    liveTabIds: new Set<string>(),
    lastUsedSeqByTabId: {},
    agentPinnedTabIds: new Set<string>(),
    suspendedByRuntimeTabId: {},
    restoringByRuntimeTabId: {},
    mountGenerationByTabId: {},
  });
}

function settledNavStatusOnSuspend(
  navStatus: PreviewSessionSnapshot["navStatus"],
  fallbackUrl: string | null,
  fallbackTitle: string | null,
): PreviewSessionSnapshot["navStatus"] {
  if (navStatus._tag === "Loading") {
    return { _tag: "Success", url: navStatus.url, title: navStatus.title };
  }
  if (navStatus._tag === "Idle" && fallbackUrl !== null) {
    return { _tag: "Success", url: fallbackUrl, title: fallbackTitle ?? "" };
  }
  return navStatus;
}

let isReconciling = false;

/**
 * Reconciles the live <webview> pool across all open threads:
 * - Keeps agent-pinned, agent-attached, visible, recording, capture-active, PiP, and restoring tabs
 *   protected from eviction (agent-pinned tabs remain pinned until closed or forgotten).
 * - Evicts LRU idle live tabs beyond `maxLive`, capturing `SuspendedWebviewSnapshot`s and marking
 *   evicted overlays `hasWebContents: false` with cleared back/forward history while keeping tab
 *   metadata persisted.
 */
export function reconcileWebviewLruPool(
  maxLive = MAX_LIVE_WEBVIEWS,
): ReadonlyArray<SuspendedWebviewSnapshot> {
  if (isReconciling) return [];
  isReconciling = true;
  try {
    const browserByThreadKey = useGoat2BrowserTabsStore.getState().byThreadKey;
    const panelByThreadKey = useRightPanelStore.getState().byThreadKey;
    const surfaceState = useBrowserSurfaceStore.getState();
    const agentCursorsByThreadId = useAgentCursorStore.getState().byThreadId;
    const activeRecordingTabIds = readActiveBrowserRecordingTabIds();
    const thumbnailState = useSpaceThumbnailStore.getState();
    const pool = useWebviewLruPoolStore.getState();

    interface LiveOpenEntry {
      readonly threadRef: NonNullable<ReturnType<typeof parseScopedThreadKey>>;
      readonly tab: Goat2BrowserTab;
      readonly runtimeTabId: string;
      readonly desktopOverlay: DesktopPreviewOverlay | null;
    }

    const liveEntriesByRuntimeId = new Map<string, LiveOpenEntry>();
    const candidates: WebviewLruCandidate[] = [];

    for (const [threadKey, threadState] of Object.entries(browserByThreadKey)) {
      const threadRef = parseScopedThreadKey(threadKey);
      if (!threadRef) continue;
      const panelState = selectThreadRightPanelState(panelByThreadKey, threadRef);
      const openTabIds = new Set(
        panelState.surfaces.flatMap((surface) =>
          surface.kind === "preview" && surface.resourceId ? [surface.resourceId] : [],
        ),
      );
      for (const tab of Object.values(threadState.tabs)) {
        if (!openTabIds.has(tab.tabId)) continue;
        const runtimeTabId = tab.runtimeTabId ?? previewRuntimeTabId(threadRef, null, tab.tabId);
        if (!pool.liveTabIds.has(runtimeTabId)) continue;
        const desktopOverlay = threadState.desktopByTabId[tab.tabId] ?? null;

        const presentation = surfaceState.byTabId[runtimeTabId];
        const isVisible = presentation?.visible === true;
        const hasBackgroundActivity = (surfaceState.activityByTabId[runtimeTabId] ?? 0) > 0;
        const isRecording = activeRecordingTabIds.has(runtimeTabId);
        const isPictureInPicture = desktopOverlay?.pictureInPicture === true;
        const isRestoring = runtimeTabId in pool.restoringByRuntimeTabId;
        const isAgentAttached = isTabAgentAttached({
          threadId: threadRef.threadId,
          tabId: tab.tabId,
          runtimeTabId,
          desktopOverlay,
          agentCursorsByThreadId,
          agentPinnedTabIds: pool.agentPinnedTabIds,
        });

        liveEntriesByRuntimeId.set(runtimeTabId, {
          threadRef,
          tab,
          runtimeTabId,
          desktopOverlay,
        });
        candidates.push({
          runtimeTabId,
          lastUsedSeq: pool.lastUsedSeqByTabId[runtimeTabId] ?? 0,
          isVisible,
          isAgentAttached,
          isRecording,
          hasBackgroundActivity,
          isPictureInPicture,
          isRestoring,
        });
      }
    }

    if (candidates.length === 0) return [];

    const partition = partitionWebviewLruPool(candidates, maxLive);
    if (partition.evictedRuntimeTabIds.length === 0) return [];

    const snapshots: SuspendedWebviewSnapshot[] = [];
    const evictedEntries: LiveOpenEntry[] = [];
    const now = Date.now();

    for (const runtimeTabId of partition.evictedRuntimeTabIds) {
      const entry = liveEntriesByRuntimeId.get(runtimeTabId);
      if (!entry) continue;
      const snapshot = buildSuspendedWebviewSnapshot({
        threadId: entry.threadRef.threadId,
        tab: entry.tab,
        runtimeTabId,
        desktopOverlay: entry.desktopOverlay,
        contentPresentation: surfaceState.byTabId[runtimeTabId]?.content ?? null,
        thumbnailsByKey: thumbnailState.byKey,
        privateByKey: thumbnailState.privateByKey,
        now,
      });
      snapshots.push(snapshot);
      evictedEntries.push(entry);
    }

    if (snapshots.length === 0) return [];

    useWebviewLruPoolStore.getState().suspendTabs(snapshots);

    for (let index = 0; index < evictedEntries.length; index += 1) {
      const entry = evictedEntries[index];
      const snapshot = snapshots[index];
      if (!entry || !snapshot || !entry.desktopOverlay) continue;
      applyPreviewDesktopState(entry.threadRef, entry.tab.tabId, {
        ...entry.desktopOverlay,
        hasWebContents: false,
        loading: false,
        canGoBack: false,
        canGoForward: false,
        navStatus: settledNavStatusOnSuspend(
          entry.desktopOverlay.navStatus,
          snapshot.url,
          snapshot.title,
        ),
      });
    }

    return snapshots;
  } finally {
    isReconciling = false;
  }
}

/** Touches a tab into the live pool and immediately reconciles against the LRU cap. */
export function touchAndReconcileWebviewTab(
  runtimeTabId: string,
  options?: { readonly pinAgent?: boolean; readonly maxLive?: number },
): ReadonlyArray<SuspendedWebviewSnapshot> {
  useWebviewLruPoolStore
    .getState()
    .touchTab(
      runtimeTabId,
      options?.pinAgent !== undefined ? { pinAgent: options.pinAgent } : undefined,
    );
  return reconcileWebviewLruPool(options?.maxLive ?? MAX_LIVE_WEBVIEWS);
}

/** Promotes a suspended tab back into the live pool and reconciles LRU eviction for idle tabs. */
export function restoreSuspendedWebviewTab(
  runtimeTabId: string,
  options?: { readonly maxLive?: number; readonly overrideUrl?: string },
): ReadonlyArray<SuspendedWebviewSnapshot> {
  useWebviewLruPoolStore.getState().restoreSuspendedTab(runtimeTabId, options?.overrideUrl);
  return reconcileWebviewLruPool(options?.maxLive ?? MAX_LIVE_WEBVIEWS);
}
