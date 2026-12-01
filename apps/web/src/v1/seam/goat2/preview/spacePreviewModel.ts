// Space preview data model and thumbnail cache shared by sidebar ThreadHoverPreviewCard
// and the bottom-left SpacesChip in the right panel.
import { parseScopedThreadKey, scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import type { AgentCursorSnapshot, ThreadCard } from "@goat2/contracts-rs";
import { create } from "zustand";
import { selectThreadRightPanelState, type RightPanelSurface } from "../../../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import {
  selectThreadAgentCursorSummary,
  type ThreadAgentCursorSummary,
} from "../browser/agentCursorStore";
import type { Goat2BrowserTab, Goat2ThreadBrowserState } from "../../previewStateStore";

export type SpacePreviewCard = Pick<ThreadCard, "title" | "status">;

export type SpaceStatusKind = "waiting" | "controlling" | "human" | "running" | "idle";

export interface ThreadSpacePreview {
  readonly threadId: string;
  readonly threadTitle: string;
  readonly tabId: string | null;
  readonly pageTitle: string;
  readonly url: string | null;
  readonly hostname: string | null;
  readonly faviconUrl: string | null;
  readonly thumbnailUrl: string | null;
  readonly statusLabel: string;
  readonly statusKind: SpaceStatusKind;
  readonly needsYou: boolean;
  readonly agentLabel: string | null;
  readonly isActiveThread: boolean;
}

interface SpaceThumbnailStoreState {
  readonly byKey: Readonly<Record<string, string>>;
}

const thumbnailKey = (threadId: string, tabId: string | null): string =>
  `${threadId}\u0000${tabId ?? ""}`;

export const useSpaceThumbnailStore = create<SpaceThumbnailStoreState>()(() => ({ byKey: {} }));

/** Stores a latest preview thumbnail data URL for a thread's browser tab or screen space. */
export function setSpacePreviewThumbnail(threadId: string, tabId: string | null, dataUrl: string): void {
  const key = thumbnailKey(threadId, tabId);
  useSpaceThumbnailStore.setState((state) =>
    state.byKey[key] === dataUrl ? state : { byKey: { ...state.byKey, [key]: dataUrl } },
  );
}

export function clearSpacePreviewThumbnail(threadId: string, tabId: string | null): void {
  const key = thumbnailKey(threadId, tabId);
  useSpaceThumbnailStore.setState((state) => {
    if (!(key in state.byKey)) return state;
    const next = { ...state.byKey };
    delete next[key];
    return { byKey: next };
  });
}

export function resetSpaceThumbnailsForTests(): void {
  useSpaceThumbnailStore.setState({ byKey: {} });
}

export function extractHostname(url: string | null): string | null {
  if (!url) return null;
  try {
    const parsed = new URL(url);
    return parsed.hostname || parsed.protocol.replace(/:$/, "");
  } catch {
    return null;
  }
}

function cardNeedsUserAttention(card: SpacePreviewCard | undefined): boolean {
  if (!card) return false;
  return card.status === "waiting" || card.status === "needs_you";
}

function cardIsRunning(card: SpacePreviewCard | undefined): boolean {
  if (!card) return false;
  return card.status === "running" || card.status === "starting";
}

function pickPrimaryTab(
  browserState: Goat2ThreadBrowserState | undefined,
  surfaces: ReadonlyArray<RightPanelSurface>,
  activeSurfaceId: string | null,
  cursor: ThreadAgentCursorSummary,
): Goat2BrowserTab | null {
  if (!browserState) return null;
  const openTabIds = new Set(
    surfaces.flatMap((surface) =>
      surface.kind === "preview" && surface.resourceId ? [surface.resourceId] : [],
    ),
  );
  const candidateTabs = Object.values(browserState.tabs).filter(
    (tab) => tab.url !== null && (openTabIds.size === 0 || openTabIds.has(tab.tabId)),
  );
  if (candidateTabs.length === 0) return null;

  if (cursor.targetId !== null) {
    const cursorMatch = candidateTabs.find(
      (tab) =>
        tab.tabId === cursor.targetId ||
        tab.runtimeTabId === cursor.targetId ||
        cursor.targetId?.endsWith(`:${tab.tabId}`),
    );
    if (cursorMatch) return cursorMatch;
  }

  const activeSurface = surfaces.find((surface) => surface.id === activeSurfaceId);
  if (activeSurface?.kind === "preview" && activeSurface.resourceId) {
    const activeTab = candidateTabs.find((tab) => tab.tabId === activeSurface.resourceId);
    if (activeTab) return activeTab;
  }

  const controlled = candidateTabs.find(
    (tab) => browserState.desktopByTabId[tab.tabId]?.controller === "agent",
  );
  if (controlled) return controlled;

  return candidateTabs[0] ?? null;
}

function resolveSpaceStatus(input: {
  readonly cursor: ThreadAgentCursorSummary;
  readonly controller: "human" | "agent" | "none";
  readonly card: SpacePreviewCard | undefined;
}): { readonly statusKind: SpaceStatusKind; readonly statusLabel: string; readonly needsYou: boolean } {
  const needsYou = input.cursor.needsYou || cardNeedsUserAttention(input.card);
  if (needsYou) {
    return { statusKind: "waiting", statusLabel: "Waiting for you", needsYou: true };
  }
  if (
    input.controller === "agent" ||
    input.cursor.phase === "moving" ||
    input.cursor.phase === "acting" ||
    input.cursor.phase === "thinking"
  ) {
    return { statusKind: "controlling", statusLabel: "Agent controlling", needsYou: false };
  }
  if (input.controller === "human") {
    return { statusKind: "human", statusLabel: "You're controlling", needsYou: false };
  }
  if (cardIsRunning(input.card) || input.cursor.active) {
    return { statusKind: "running", statusLabel: "Running", needsYou: false };
  }
  return { statusKind: "idle", statusLabel: "Open tab", needsYou: false };
}

export interface CollectSpacesInput {
  readonly currentThreadId: string | null;
  readonly browserByThreadKey: Readonly<Record<string, Goat2ThreadBrowserState>>;
  readonly panelByThreadKey: Parameters<typeof selectThreadRightPanelState>[0];
  readonly cursorsByThreadId: Readonly<Record<string, Readonly<Record<string, AgentCursorSnapshot>>>>;
  readonly thumbnailsByKey: Readonly<Record<string, string>>;
  readonly cards: Readonly<Record<string, SpacePreviewCard>>;
}

export interface ThreadSpaceSliceInput {
  readonly threadId: string;
  readonly isActiveThread: boolean;
  readonly browserState: Goat2ThreadBrowserState | undefined;
  readonly surfaces: ReadonlyArray<RightPanelSurface>;
  readonly activeSurfaceId: string | null;
  readonly cursor: ThreadAgentCursorSummary;
  readonly thumbnailsByKey: Readonly<Record<string, string>>;
  readonly card: SpacePreviewCard | undefined;
  readonly fallbackTitle?: string;
}

/** Builds a hover-preview descriptor from per-thread state slices without subscribing to global maps. */
export function buildThreadSpacePreviewFromSlice(
  input: ThreadSpaceSliceInput,
): ThreadSpacePreview | null {
  const { threadId, browserState, surfaces, activeSurfaceId, cursor, card, fallbackTitle } = input;
  const tab = pickPrimaryTab(browserState, surfaces, activeSurfaceId, cursor);
  if (tab === null && !cursor.active) return null;

  const desktop = tab ? (browserState?.desktopByTabId[tab.tabId] ?? null) : null;
  const nav = desktop && desktop.navStatus._tag !== "Idle" ? desktop.navStatus : null;
  const url = nav?.url ?? tab?.url ?? null;
  const hostname = extractHostname(url);
  const threadTitle = card?.title?.trim() || fallbackTitle?.trim() || "Thread";
  const pageTitle = nav?.title?.trim() || tab?.title?.trim() || hostname || threadTitle;
  const faviconUrl = desktop?.favicon?.dataUrl ?? tab?.favicon?.dataUrl ?? null;
  const thumbnailUrl =
    input.thumbnailsByKey[thumbnailKey(threadId, tab?.tabId ?? null)] ??
    input.thumbnailsByKey[thumbnailKey(threadId, null)] ??
    null;
  const { statusKind, statusLabel, needsYou } = resolveSpaceStatus({
    cursor,
    controller: desktop?.controller ?? "none",
    card,
  });

  return {
    threadId,
    threadTitle,
    tabId: tab?.tabId ?? null,
    pageTitle,
    url,
    hostname,
    faviconUrl,
    thumbnailUrl,
    statusLabel,
    statusKind,
    needsYou,
    agentLabel: cursor.label,
    isActiveThread: input.isActiveThread,
  };
}

/** Builds a hover-preview descriptor for a single thread, or null if it has no active browser/cursor space. */
export function collectThreadSpacePreview(
  threadId: string,
  input: CollectSpacesInput,
  fallbackTitle?: string,
): ThreadSpacePreview | null {
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
  const key = scopedThreadKey(ref);
  const browserState = input.browserByThreadKey[key];
  const panelState = selectThreadRightPanelState(input.panelByThreadKey, ref);
  const cursor = selectThreadAgentCursorSummary(input.cursorsByThreadId, threadId);
  return buildThreadSpacePreviewFromSlice({
    threadId,
    isActiveThread: threadId === input.currentThreadId,
    browserState,
    surfaces: panelState.surfaces,
    activeSurfaceId: panelState.activeSurfaceId,
    cursor,
    thumbnailsByKey: input.thumbnailsByKey,
    card: input.cards[threadId],
    ...(fallbackTitle !== undefined ? { fallbackTitle } : {}),
  });
}

const STATUS_RANK: Record<SpaceStatusKind, number> = {
  waiting: 0,
  controlling: 1,
  running: 2,
  human: 3,
  idle: 4,
};

/** Collects all active browser/agent spaces across threads, ordered with waiting & active agents first. */
export function collectActiveSpaces(input: CollectSpacesInput): ReadonlyArray<ThreadSpacePreview> {
  const threadIds = new Set<string>();
  for (const threadKey of Object.keys(input.browserByThreadKey)) {
    const ref = parseScopedThreadKey(threadKey);
    if (ref) threadIds.add(ref.threadId);
  }
  for (const threadId of Object.keys(input.cursorsByThreadId)) {
    threadIds.add(threadId);
  }
  const previews: ThreadSpacePreview[] = [];
  for (const threadId of threadIds) {
    const preview = collectThreadSpacePreview(threadId, input);
    if (preview !== null) previews.push(preview);
  }
  return previews.toSorted((left, right) => {
    if (left.isActiveThread !== right.isActiveThread) return left.isActiveThread ? 1 : -1;
    const rankDiff = STATUS_RANK[left.statusKind] - STATUS_RANK[right.statusKind];
    if (rankDiff !== 0) return rankDiff;
    return left.threadTitle.localeCompare(right.threadTitle);
  });
}
