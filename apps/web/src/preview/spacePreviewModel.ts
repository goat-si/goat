// Space preview data model and thumbnail cache shared by sidebar ThreadHoverPreviewCard
// and the SpacesChip in the right panel.
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { parseScopedThreadKey } from "../scopedThreadKey.ts";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { AgentCursorSnapshot, ThreadCard } from "@goat2/contracts-rs";
import { create } from "zustand";
import { selectThreadRightPanelState, type RightPanelSurface } from "../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import {
  EMPTY_THREAD_AGENT_CURSOR_SUMMARY,
  selectThreadAgentCursorSummary,
  type ThreadAgentCursorSummary,
} from "../browser/agentCursorStore";
import type { Goat2BrowserTab, Goat2ThreadBrowserState } from "../previewStateStore";
import { threadKey } from "../host/threadIdentity";

export type SpacePreviewCard = Pick<ThreadCard, "title" | "status"> & {
  readonly updatedAt?: string | undefined;
  readonly archivedAt?: string | null | undefined;
  readonly activeRunId?: string | null | undefined;
};

export const DEFAULT_SPACE_IDLE_TTL_MS = 86_400_000;

export type SpaceStatusKind = "waiting" | "controlling" | "human" | "running" | "idle";

export interface SpaceThumbnailEntry {
  readonly dataUrl: string;
  readonly capturedAt: number;
}

export interface ThreadSpacePreview {
  readonly environmentId: EnvironmentId;
  readonly threadId: string;
  readonly threadTitle: string;
  readonly tabId: string | null;
  readonly pageTitle: string;
  readonly url: string | null;
  readonly hostname: string | null;
  readonly faviconUrl: string | null;
  readonly thumbnailUrl: string | null;
  readonly thumbnailCapturedAt: number | null;
  readonly isPrivatePage: boolean;
  readonly lastActivityAt: number | null;
  readonly statusLabel: string;
  readonly statusKind: SpaceStatusKind;
  readonly needsYou: boolean;
  readonly agentLabel: string | null;
  readonly isActiveThread: boolean;
  readonly closeProtected?: boolean;
}

interface SpaceThumbnailStoreState {
  readonly byKey: Readonly<Record<string, SpaceThumbnailEntry>>;
  readonly privateByKey: Readonly<Record<string, true>>;
}

const MAX_SPACE_THUMBNAILS = 64;

export const spaceThumbnailKey = (threadId: string, tabId: string | null): string =>
  `${threadId}\u0000${tabId ?? ""}`;

export const useSpaceThumbnailStore = create<SpaceThumbnailStoreState>()(() => ({
  byKey: {},
  privateByKey: {},
}));

const BLOCKED_PREVIEW_PROTOCOLS = new Set([
  "about:",
  "blob:",
  "chrome:",
  "chrome-extension:",
  "data:",
  "devtools:",
  "electron:",
  "file:",
  "javascript:",
  "view-source:",
]);

const SENSITIVE_HOST_PATTERN =
  /(?:^|\.)(?:auth|login|signin|sign-in|sso|oauth|accounts?|vault|1password|bitwarden|lastpass|dashlane|keychain|bank|banking|chase|wellsfargo|bankofamerica|citibank|stripe|paypal|checkout|billing|pay)(?:\.|$)/i;

const SENSITIVE_PATH_PATTERN =
  /\/(?:login|signin|sign-in|sign_in|logout|auth|oauth|sso|password|reset-password|2fa|mfa|otp|checkout|payment|billing|credit-card|wallet|bank|banking|secret|secrets|token|tokens|api-keys|credentials)(?:\/|$)/i;

const SENSITIVE_QUERY_KEYS = new Set([
  "auth",
  "code",
  "id_token",
  "password",
  "passwd",
  "secret",
  "token",
  "access_token",
]);

/** Returns true when a URL is blocked, local-scheme, auth/banking, or otherwise sensitive for preview capture. */
export function isSensitivePreviewUrl(url: string | null | undefined): boolean {
  if (!url) return true;
  const trimmed = url.trim();
  if (trimmed.length === 0) return true;
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return true;
  }
  const protocol = parsed.protocol.toLowerCase();
  if (BLOCKED_PREVIEW_PROTOCOLS.has(protocol)) return true;
  if (protocol !== "http:" && protocol !== "https:") return true;
  if (parsed.username.length > 0 || parsed.password.length > 0) return true;
  if (SENSITIVE_HOST_PATTERN.test(parsed.hostname)) return true;
  if (SENSITIVE_PATH_PATTERN.test(parsed.pathname)) return true;
  for (const key of parsed.searchParams.keys()) {
    if (SENSITIVE_QUERY_KEYS.has(key.toLowerCase())) return true;
  }
  return false;
}

/**
 * Stores the newest preview thumbnail data URL for a thread's space.
 * Retains only one thumbnail per thread space and enforces an upper bound to avoid unbounded memory growth.
 */
export function setSpacePreviewThumbnail(
  threadId: string,
  tabId: string | null,
  dataUrl: string,
  capturedAt = Date.now(),
): void {
  const key = spaceThumbnailKey(threadId, tabId);
  const threadPrefix = `${threadId}\u0000`;
  useSpaceThumbnailStore.setState((state) => {
    const existing = state.byKey[key];
    const hasStaleThreadKey = Object.keys(state.byKey).some(
      (entryKey) => entryKey !== key && entryKey.startsWith(threadPrefix),
    );
    const wasPrivate = key in state.privateByKey;
    if (
      existing !== undefined &&
      existing.dataUrl === dataUrl &&
      existing.capturedAt === capturedAt &&
      !hasStaleThreadKey &&
      !wasPrivate
    ) {
      return state;
    }

    const nextByKey: Record<string, SpaceThumbnailEntry> = {};
    for (const [entryKey, entry] of Object.entries(state.byKey)) {
      if (!entryKey.startsWith(threadPrefix)) {
        nextByKey[entryKey] = entry;
      }
    }
    nextByKey[key] = { dataUrl, capturedAt };

    const entries = Object.entries(nextByKey);
    if (entries.length > MAX_SPACE_THUMBNAILS) {
      entries.sort((left, right) => left[1].capturedAt - right[1].capturedAt);
      const excess = entries.length - MAX_SPACE_THUMBNAILS;
      for (let i = 0; i < excess; i += 1) {
        const oldestKey = entries[i]?.[0];
        if (oldestKey && oldestKey !== key) delete nextByKey[oldestKey];
      }
    }

    if (!wasPrivate) {
      return { byKey: nextByKey, privateByKey: state.privateByKey };
    }
    const nextPrivate = { ...state.privateByKey };
    delete nextPrivate[key];
    return { byKey: nextByKey, privateByKey: nextPrivate };
  });
}

export function clearSpacePreviewThumbnail(threadId: string, tabId: string | null): void {
  const key = spaceThumbnailKey(threadId, tabId);
  const threadPrefix = `${threadId}\u0000`;
  useSpaceThumbnailStore.setState((state) => {
    const keysToRemove =
      tabId === null
        ? Object.keys(state.byKey).filter((entryKey) => entryKey.startsWith(threadPrefix))
        : key in state.byKey
          ? [key]
          : [];
    if (keysToRemove.length === 0) return state;
    const next = { ...state.byKey };
    for (const removeKey of keysToRemove) delete next[removeKey];
    return { byKey: next, privateByKey: state.privateByKey };
  });
}

/** Marks a space tab as private/sensitive and immediately clears any cached thumbnail for it. */
export function setSpacePreviewPrivate(
  threadId: string,
  tabId: string | null,
  isPrivate: boolean,
): void {
  const key = spaceThumbnailKey(threadId, tabId);
  const threadPrefix = `${threadId}\u0000`;
  useSpaceThumbnailStore.setState((state) => {
    if (isPrivate) {
      const hasThumbnail =
        tabId === null
          ? Object.keys(state.byKey).some((entryKey) => entryKey.startsWith(threadPrefix))
          : key in state.byKey;
      const alreadyPrivate = state.privateByKey[key] === true;
      if (!hasThumbnail && alreadyPrivate) return state;
      const nextByKey = hasThumbnail ? { ...state.byKey } : state.byKey;
      if (hasThumbnail) {
        if (tabId === null) {
          for (const entryKey of Object.keys(nextByKey)) {
            if (entryKey.startsWith(threadPrefix)) delete (nextByKey as Record<string, unknown>)[entryKey];
          }
        } else {
          delete (nextByKey as Record<string, unknown>)[key];
        }
      }
      return {
        byKey: nextByKey,
        privateByKey: alreadyPrivate ? state.privateByKey : { ...state.privateByKey, [key]: true },
      };
    }
    if (!(key in state.privateByKey)) return state;
    const nextPrivate = { ...state.privateByKey };
    delete nextPrivate[key];
    return { byKey: state.byKey, privateByKey: nextPrivate };
  });
}

export function resetSpaceThumbnailsForTests(): void {
  useSpaceThumbnailStore.setState({ byKey: {}, privateByKey: {} });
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

function parseTimestampMs(iso: string | undefined): number | null {
  if (!iso) return null;
  const parsed = Date.parse(iso);
  return Number.isFinite(parsed) ? parsed : null;
}

function cardNeedsUserAttention(card: SpacePreviewCard | undefined): boolean {
  if (!card) return false;
  return card.status === "waiting" || card.status === "needs_you";
}

function cardIsRunning(card: SpacePreviewCard | undefined): boolean {
  if (!card) return false;
  return card.status === "running" || card.status === "starting" || Boolean(card.activeRunId);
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
  return { statusKind: "idle", statusLabel: "Idle", needsYou: false };
}

export interface CollectSpacesInput {
  /** The open thread's store key (threadKey): its raw id on this machine, machine-scoped on another, so a local and a
   * remote space with the same raw thread id are told apart (spaceThreadKey). */
  readonly currentThreadId: string | null;
  readonly nowMs?: number;
  readonly idleTtlMs?: number;
  readonly browserByThreadKey: Readonly<Record<string, Goat2ThreadBrowserState>>;
  readonly panelByThreadKey: Parameters<typeof selectThreadRightPanelState>[0];
  /** Preferred coordinate-free cursor summaries (skips 60fps pointer-move re-renders). */
  readonly cursorSummariesByThreadId?: Readonly<Record<string, ThreadAgentCursorSummary>>;
  /** Optional fallback raw cursor map for callers/tests without precomputed summaries. */
  readonly cursorsByThreadId?: Readonly<Record<string, Readonly<Record<string, AgentCursorSnapshot>>>>;
  readonly thumbnailsByKey: Readonly<Record<string, SpaceThumbnailEntry>>;
  readonly privateByKey?: Readonly<Record<string, true>>;
  readonly cards: Readonly<Record<string, SpacePreviewCard>>;
  readonly untitledThread?: string;
}

/** The store key (threadKey) of the thread a space belongs to: its raw id on this machine, machine-scoped on another.
 * Spaces compare against the open thread and open their thread by it. */
export function spaceThreadKey(space: { readonly environmentId: EnvironmentId; readonly threadId: string }): string {
  return threadKey(space.threadId, space.environmentId === GOAT2_ENVIRONMENT_ID ? null : { nodeId: space.environmentId });
}

function cardForSpace(input: CollectSpacesInput, threadId: string, environmentId: EnvironmentId): SpacePreviewCard | undefined {
  return input.cards[spaceThreadKey({ environmentId, threadId })];
}

export interface ThreadSpaceSliceInput {
  readonly environmentId?: EnvironmentId;
  readonly threadId: string;
  readonly isActiveThread: boolean;
  readonly browserState: Goat2ThreadBrowserState | undefined;
  readonly surfaces: ReadonlyArray<RightPanelSurface>;
  readonly activeSurfaceId: string | null;
  readonly cursor: ThreadAgentCursorSummary;
  readonly thumbnailsByKey: Readonly<Record<string, SpaceThumbnailEntry>>;
  readonly privateByKey?: Readonly<Record<string, true>>;
  readonly card: SpacePreviewCard | undefined;
  readonly fallbackTitle?: string;
  /** The name of a thread without a title, in the interface language. */
  readonly untitledThread?: string;
  readonly tab?: Goat2BrowserTab;
}

/** Builds a hover-preview descriptor from per-thread state slices without subscribing to global maps. */
export function buildThreadSpacePreviewFromSlice(
  input: ThreadSpaceSliceInput,
): ThreadSpacePreview | null {
  const { threadId, browserState, surfaces, activeSurfaceId, cursor, card, fallbackTitle } = input;
  const tab = input.tab ?? pickPrimaryTab(browserState, surfaces, activeSurfaceId, cursor);
  if (tab === null && !cursor.active) return null;

  const desktop = tab ? (browserState?.desktopByTabId[tab.tabId] ?? null) : null;
  const nav = desktop && desktop.navStatus._tag !== "Idle" ? desktop.navStatus : null;
  const url = nav?.url ?? tab?.url ?? null;
  const hostname = extractHostname(url);
  const threadTitle = card?.title?.trim() || fallbackTitle?.trim() || (input.untitledThread ?? "Thread");
  const pageTitle = nav?.title?.trim() || tab?.title?.trim() || hostname || threadTitle;
  const faviconUrl = desktop?.favicon?.dataUrl ?? tab?.favicon?.dataUrl ?? null;

  const tabThumbKey = spaceThumbnailKey(threadId, tab?.tabId ?? null);
  const nullThumbKey = spaceThumbnailKey(threadId, null);
  const isPrivatePage =
    (url !== null && isSensitivePreviewUrl(url)) ||
    input.privateByKey?.[tabThumbKey] === true ||
    input.privateByKey?.[nullThumbKey] === true;
  const thumbnailEntry = isPrivatePage
    ? null
    : (input.thumbnailsByKey[tabThumbKey] ?? input.thumbnailsByKey[nullThumbKey] ?? null);
  const thumbnailUrl = thumbnailEntry?.dataUrl ?? null;
  const thumbnailCapturedAt = thumbnailEntry?.capturedAt ?? null;
  const cardUpdatedAt = parseTimestampMs(card?.updatedAt);
  const desktopUpdatedAt = parseTimestampMs(desktop?.updatedAt);
  const baseActivityAt = thumbnailCapturedAt === null ? cardUpdatedAt :
    cardUpdatedAt === null ? thumbnailCapturedAt : Math.max(thumbnailCapturedAt, cardUpdatedAt);
  const lastActivityAt = desktopUpdatedAt === null ? baseActivityAt :
    baseActivityAt === null ? desktopUpdatedAt : Math.max(baseActivityAt, desktopUpdatedAt);

  const { statusKind, statusLabel, needsYou } = resolveSpaceStatus({
    cursor,
    controller: desktop?.controller ?? "none",
    card,
  });

  const resolvedEnvId =
    input.environmentId ??
    (cursor.environmentId ? EnvironmentId.make(cursor.environmentId) : GOAT2_ENVIRONMENT_ID);

  return {
    environmentId: resolvedEnvId,
    threadId,
    threadTitle,
    tabId: tab?.tabId ?? null,
    pageTitle,
    url,
    hostname,
    faviconUrl,
    thumbnailUrl,
    thumbnailCapturedAt,
    isPrivatePage,
    lastActivityAt,
    statusLabel,
    statusKind,
    needsYou,
    agentLabel: cursor.label,
    isActiveThread: input.isActiveThread,
    closeProtected: desktop?.hasWebContents === true && (
      desktop.captureKnown !== true || desktop.responsivenessKnown !== true ||
      desktop.loading || desktop.audible || desktop.pictureInPicture ||
      desktop.capturing || desktop.unresponsive
    ),
  };
}

function resolveCursorSummary(
  input: CollectSpacesInput,
  threadId: string,
  environmentId?: EnvironmentId,
): ThreadAgentCursorSummary {
  let summary: ThreadAgentCursorSummary;
  if (input.cursorSummariesByThreadId !== undefined) {
    summary = input.cursorSummariesByThreadId[threadId] ?? EMPTY_THREAD_AGENT_CURSOR_SUMMARY;
  } else if (input.cursorsByThreadId !== undefined) {
    summary = selectThreadAgentCursorSummary(input.cursorsByThreadId, threadId);
  } else {
    return EMPTY_THREAD_AGENT_CURSOR_SUMMARY;
  }
  return environmentId && summary.environmentId && summary.environmentId !== environmentId
    ? EMPTY_THREAD_AGENT_CURSOR_SUMMARY : summary;
}

/** Builds a hover-preview descriptor for a single thread, or null if it has no active browser/cursor space. */
export function collectThreadSpacePreview(
  threadId: string,
  input: CollectSpacesInput,
  fallbackTitle?: string,
  environmentId?: EnvironmentId,
): ThreadSpacePreview | null {
  const cursor = resolveCursorSummary(input, threadId, environmentId);
  const resolvedEnvId =
    environmentId ??
    (cursor.environmentId ? EnvironmentId.make(cursor.environmentId) : GOAT2_ENVIRONMENT_ID);
  const ref = scopeThreadRef(resolvedEnvId, ThreadId.make(threadId));
  const key = scopedThreadKey(ref);
  const browserState = input.browserByThreadKey[key];
  const panelState = selectThreadRightPanelState(input.panelByThreadKey, ref);
  return buildThreadSpacePreviewFromSlice({
    environmentId: resolvedEnvId,
    threadId,
    isActiveThread: spaceThreadKey({ environmentId: resolvedEnvId, threadId }) === input.currentThreadId,
    browserState,
    surfaces: panelState.surfaces,
    activeSurfaceId: panelState.activeSurfaceId,
    cursor,
    thumbnailsByKey: input.thumbnailsByKey,
    ...(input.privateByKey !== undefined ? { privateByKey: input.privateByKey } : {}),
    card: cardForSpace(input, threadId, resolvedEnvId),
    ...(input.untitledThread !== undefined ? { untitledThread: input.untitledThread } : {}),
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

/** Every registered browser tab, including tabs hidden by the display policy. */
export function collectManageableSpaces(input: CollectSpacesInput): ReadonlyArray<ThreadSpacePreview> {
  const result: ThreadSpacePreview[] = [];
  for (const [key, browserState] of Object.entries(input.browserByThreadKey)) {
    const ref = parseScopedThreadKey(key);
    if (!ref) continue;
    const panel = selectThreadRightPanelState(input.panelByThreadKey, ref);
    const cursor = resolveCursorSummary(input, ref.threadId, ref.environmentId);
    for (const tab of Object.values(browserState.tabs)) {
      const preview = buildThreadSpacePreviewFromSlice({
        environmentId: ref.environmentId,
        threadId: ref.threadId,
        isActiveThread: spaceThreadKey(ref) === input.currentThreadId,
        browserState,
        surfaces: panel.surfaces,
        activeSurfaceId: panel.activeSurfaceId,
        cursor,
        thumbnailsByKey: input.thumbnailsByKey,
        ...(input.privateByKey !== undefined ? { privateByKey: input.privateByKey } : {}),
        card: cardForSpace(input, ref.threadId, ref.environmentId),
        ...(input.untitledThread !== undefined ? { untitledThread: input.untitledThread } : {}),
        tab,
      });
      if (preview) result.push(preview);
    }
  }
  return result;
}

export function isIdleSpaceCloseEligible(space: ThreadSpacePreview, nowMs: number, idleTtlMs = DEFAULT_SPACE_IDLE_TTL_MS): boolean {
  return !space.isActiveThread && !space.closeProtected && space.statusKind === "idle" && space.lastActivityAt !== null &&
    nowMs >= space.lastActivityAt + idleTtlMs;
}

/** Collects all active browser/agent spaces across threads, ordered with waiting & active agents first. */
export function collectActiveSpaces(input: CollectSpacesInput): ReadonlyArray<ThreadSpacePreview> {
  const refs = new Map<string, { threadId: string; environmentId: EnvironmentId }>();
  for (const threadKey of Object.keys(input.browserByThreadKey)) {
    const ref = parseScopedThreadKey(threadKey);
    if (ref) refs.set(scopedThreadKey(ref), ref);
  }
  if (input.cursorSummariesByThreadId !== undefined) {
    for (const [threadId, summary] of Object.entries(input.cursorSummariesByThreadId)) {
      const ref = scopeThreadRef(summary.environmentId ? EnvironmentId.make(summary.environmentId) : GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
      if (!refs.has(scopedThreadKey(ref))) refs.set(scopedThreadKey(ref), ref);
    }
  } else if (input.cursorsByThreadId !== undefined) {
    for (const threadId of Object.keys(input.cursorsByThreadId)) {
      const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
      if (!refs.has(scopedThreadKey(ref))) refs.set(scopedThreadKey(ref), ref);
    }
  }

  const previews: ThreadSpacePreview[] = [];
  for (const { threadId, environmentId } of refs.values()) {
    const preview = collectThreadSpacePreview(threadId, input, undefined, environmentId);
    if (preview !== null) {
      const protectedSpace = preview.isActiveThread || preview.statusKind !== "idle" || preview.closeProtected;
      const expired = preview.lastActivityAt !== null &&
        (input.nowMs ?? Date.now()) >= preview.lastActivityAt + (input.idleTtlMs ?? DEFAULT_SPACE_IDLE_TTL_MS);
      if (protectedSpace || preview.lastActivityAt === null || (!cardForSpace(input, threadId, environmentId)?.archivedAt && !expired)) previews.push(preview);
    }
  }
  return previews.toSorted((left, right) => {
    if (left.isActiveThread !== right.isActiveThread) return left.isActiveThread ? 1 : -1;
    const rankDiff = STATUS_RANK[left.statusKind] - STATUS_RANK[right.statusKind];
    if (rankDiff !== 0) return rankDiff;
    return left.threadTitle.localeCompare(right.threadTitle);
  });
}
