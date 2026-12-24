import { useLatestRef } from "../lib/useLatest.ts";
import { syncDocumentPlatformAttribute } from "../lib/platform.ts";
import { workspaceRelativeFilePath } from "../workspaceRelativePath.ts";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import { runningCardCounts } from "../host/cardSelectors.ts";
// Renderer wiring for Wave 1 Electron preload bridges (window.goat2Desktop, apps/desktop/src/preload.cts:166-201):
// - onDeepLink: validates and navigates to goat-thread://v1/<threadId> (bot thread in Bot mode, user thread in Threads mode)
//   and opens Settings at the page a settings link names (#5621)
// - onOpenFile: validates containment and opens a workspace file in the matching non-bot thread's right-panel Files viewer
//   (both wait until the host's cards have caught up, then replay in arrival order)
// - setPowerSaveBlock: ref-counted per-mode power-save block while any local (non-fenced, non-remote) thread is running
//   and the local host's keepAwakeWhileAgentsWork setting is on
// - startFileDrag / pickFolder / getPathForFile: thin safe wrappers for renderer surfaces (e.g. V1FilesSurface)
import { useEffect, useRef, useState } from "react";
import type { BotProfile, ThreadCard } from "../host/wire.ts";
import type { PoolSnapshot } from "../bot-home/poolMainBot.ts";
import { openThreadPatch } from "../notifications/openThreadPatch.ts";
import { threadKey, threadKeyNodeId } from "../host/threadIdentity.ts";
import { parseThreadStartPath, type ThreadStartPath } from "../lib/threadAppLinks.ts";
import { decodePanelTab } from "../rightPanel/panelHandoff.ts";
import { rightPanelHost } from "../rightPanel/panelHost.ts";
import { useRightPanelStore } from "../rightPanelStore.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { markInferredThreadKey } from "../threads/inferredThreadKeys.ts";
import { markLinkedThreadKey } from "../threads/linkedThreadKeys.ts";
import type { UiState } from "../ui-state/uiState.ts";
import { handleIncomingSnapShotEvent, refreshSnapShotState } from "./snapShot.ts";

import type { Goat2DesktopBridge as DesktopBridge, DesktopPowerSaveBlockMode } from "../env.d.ts";
export type { DesktopDeepLink, DesktopSettingsDeepLink, DesktopThreadDeepLink } from "../env.d.ts";
export type Goat2DesktopBridge = Partial<DesktopBridge>;
export type PowerSaveBlockMode = DesktopPowerSaveBlockMode;

export const ACTIVE_LOCAL_RUNS_POWER_KEY = "goat2:active-local-runs";

/** Open-file and deep-link events kept while the host's cards catch up; older ones are dropped beyond this. */
export const MAX_PENDING_DESKTOP_EVENTS = 32;

const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;
/** A settings page a deep link may open (apps/desktop/src/app/deepLinks.ts parseSettingsDeepLink builds this shape). */
const SETTINGS_DEEP_LINK_PATH_RE = /^\/settings(?:\/[a-z0-9][a-z0-9-]{0,63}){0,3}$/;
const CONTROL_OR_WHITESPACE_RE = /[\s\u0000-\u001f\u007f]/;
const WINDOWS_DRIVE_ABS_RE = /^[A-Za-z]:[\\/]/;
const MAX_THREAD_ID_LENGTH = 256;

export function readGoat2DesktopBridge(): Goat2DesktopBridge | null {
  if (typeof window === "undefined") return null;
  const bridge = window.goat2Desktop;
  return bridge ?? null;
}

export function hasDesktopFileDrag(): boolean {
  return typeof readGoat2DesktopBridge()?.startFileDrag === "function";
}

export async function startDesktopFileDrag(absPath: string): Promise<boolean> {
  const bridge = readGoat2DesktopBridge();
  if (!bridge?.startFileDrag || !absPath.trim()) return false;
  try {
    return await bridge.startFileDrag(absPath);
  } catch {
    return false;
  }
}

export async function pickDesktopFolder(options?: { readonly initialPath?: string }): Promise<string | null> {
  const bridge = readGoat2DesktopBridge();
  if (!bridge?.pickFolder) return null;
  try {
    return await bridge.pickFolder(options);
  } catch {
    return null;
  }
}

/** Older preload versions expose only the single-folder picker. */
export async function pickDesktopFolders(options?: { readonly initialPath?: string }): Promise<string[]> {
  const bridge = readGoat2DesktopBridge();
  if (bridge?.pickFolders) return bridge.pickFolders(options);
  const folder = await bridge?.pickFolder?.(options);
  return folder ? [folder] : [];
}

export function getDesktopPathForFile(file: File): string | null {
  const bridge = readGoat2DesktopBridge();
  if (!bridge?.getPathForFile) return null;
  try {
    const path = bridge.getPathForFile(file);
    return path.length > 0 ? path : null;
  } catch {
    return null;
  }
}

/** Validates a deep-link threadId (mirrors apps/desktop/src/app/deepLinks.ts segment hygiene). */
export function sanitizeDeepLinkThreadId(rawThreadId: unknown): string | null {
  if (typeof rawThreadId !== "string") return null;
  const trimmed = rawThreadId.trim();
  if (
    trimmed.length === 0 ||
    trimmed.length > MAX_THREAD_ID_LENGTH ||
    trimmed === "." ||
    trimmed === ".." ||
    trimmed.includes("/") ||
    trimmed.includes("\\") ||
    trimmed.includes("?") ||
    trimmed.includes("#") ||
    CONTROL_OR_WHITESPACE_RE.test(trimmed)
  ) {
    return null;
  }
  if (trimmed.includes("%")) {
    let decoded: string;
    try {
      decoded = decodeURIComponent(trimmed);
    } catch {
      return null;
    }
    if (
      decoded.length === 0 ||
      decoded === "." ||
      decoded === ".." ||
      decoded.includes("/") ||
      decoded.includes("\\") ||
      CONTROL_CHAR_RE.test(decoded)
    ) {
      return null;
    }
  }
  return trimmed;
}

/** An id a link already percent-decoded (a channel or app-route link's thread, any link's machine): checked as written. */
function sanitizeDecodedDeepLinkId(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const id = raw.trim();
  return id.length === 0 || id.length > MAX_THREAD_ID_LENGTH || id === "." || id === ".." || /[/\\?#]/.test(id) || CONTROL_OR_WHITESPACE_RE.test(id) ? null : id;
}

/**
 * #5665: the cards key of a linked thread, its id and machine each checked as a deep-link id; null when either is off.
 * A goat-thread id comes as written in the link (sanitizeDeepLinkThreadId checks its encoded form); the channel and
 * app-route links' ids, and every machine id, are already decoded and must not be decoded again.
 */
export function deepLinkThreadKey(rawThreadId: unknown, rawMachineId: unknown, decoded = true): string | null {
  const threadId = decoded ? sanitizeDecodedDeepLinkId(rawThreadId) : sanitizeDeepLinkThreadId(rawThreadId);
  if (threadId === null) return null;
  if (rawMachineId === undefined || rawMachineId === null) return threadId;
  const nodeId = sanitizeDecodedDeepLinkId(rawMachineId);
  return nodeId === null ? null : threadKey(threadId, { nodeId });
}

/** True when at least one local (non-forwarded, non-fenced) thread is actively running. */
export function hasActiveLocalRunningThread(cards: Readonly<Record<string, ThreadCard>>): boolean {
  return runningCardCounts(cards).local > 0;
}

function isAbsoluteLocalPath(rawPath: string): boolean {
  if (rawPath.length === 0 || CONTROL_CHAR_RE.test(rawPath) || rawPath.startsWith("~")) return false;
  if (WINDOWS_DRIVE_ABS_RE.test(rawPath)) return true;
  return rawPath.startsWith("/") && !rawPath.startsWith("//");
}

function normalizeContainedAbsolutePath(rawPath: string): string | null {
  const trimmed = rawPath.trim();
  if (!isAbsoluteLocalPath(trimmed)) return null;
  const replaced = trimmed.replaceAll("\\", "/");
  const isWindows = /^[A-Za-z]:\//.test(replaced);
  const rootPrefix = isWindows ? `${replaced.slice(0, 2)}/` : "/";
  const remainder = replaced.slice(rootPrefix.length);
  const rawSegments = remainder.split("/");
  const cleanSegments: string[] = [];
  for (const segment of rawSegments) {
    if (segment === "") continue;
    // Reject traversal / dot-only escape segments rather than silently collapsing them.
    if (segment === "." || (/^[. ]+$/.test(segment) && (segment.match(/\./g)?.length ?? 0) >= 2)) {
      return null;
    }
    cleanSegments.push(segment);
  }
  return cleanSegments.length === 0 ? rootPrefix : `${rootPrefix}${cleanSegments.join("/")}`;
}

export interface OpenFileTargetMatch {
  readonly threadId: string;
  readonly cwd: string;
  readonly relativePath: string | null;
}

/**
 * Matches an OS-opened file or folder path against local non-bot thread workspaces, preferring the active
 * thread and deepest cwd. Rejects relative paths, `..` traversal segments, and bot threads (which do not
 * mount the right-panel Files viewer).
 */
export function resolveOpenFileTarget(
  filePath: string,
  cards: Readonly<Record<string, ThreadCard>>,
  activeThreadId: string | null,
): OpenFileTargetMatch | null {
  const normalizedTarget = normalizeContainedAbsolutePath(filePath);
  if (normalizedTarget === null) return null;

  let best: (OpenFileTargetMatch & { readonly cwdLength: number; readonly updatedAt: string; readonly isActive: boolean }) | null = null;

  for (const card of Object.values(cards)) {
    if (card.archivedAt != null || card.machine != null) continue;
    // Bot home does not mount V1FilesSurface; only target regular user threads.
    if (card.kind === "bot" || card.botId != null) continue;
    const rawCwd = effectiveThreadCwd(card);
    if (!rawCwd) continue;
    const normalizedCwd = normalizeContainedAbsolutePath(rawCwd);
    if (normalizedCwd === null) continue;

    const relative = workspaceRelativeFilePath(normalizedTarget, normalizedCwd);
    if (relative === null) continue;
    const relativePath = relative === "." ? null : relative;

    const isActive = card.id === activeThreadId;
    const candidate = {
      threadId: card.id,
      cwd: rawCwd,
      relativePath,
      cwdLength: normalizedCwd.length,
      updatedAt: card.updatedAt,
      isActive,
    };
    if (
      best === null ||
      (candidate.isActive && !best.isActive) ||
      (candidate.isActive === best.isActive && candidate.cwdLength > best.cwdLength) ||
      (candidate.isActive === best.isActive &&
        candidate.cwdLength === best.cwdLength &&
        candidate.updatedAt > best.updatedAt)
    ) {
      best = candidate;
    }
  }

  if (best === null) return null;
  return {
    threadId: best.threadId,
    cwd: best.cwd,
    relativePath: best.relativePath,
  };
}

export interface OpenFileInThreadRequest {
  readonly threadId: string;
  readonly relativePath: string | null;
}

type OpenFileInThreadHandler = (request: OpenFileInThreadRequest) => void;
let openFileInThreadHandler: OpenFileInThreadHandler | null = null;

/** Registers the right-panel Files opener (installed by the v1 Files surface seam without coupling App.tsx to the lifted Files surface). */
export function registerOpenFileInThreadHandler(handler: OpenFileInThreadHandler): () => void {
  openFileInThreadHandler = handler;
  return () => {
    if (openFileInThreadHandler === handler) openFileInThreadHandler = null;
  };
}

export function openFileInThreadPanel(request: OpenFileInThreadRequest): boolean {
  if (!openFileInThreadHandler) return false;
  openFileInThreadHandler(request);
  return true;
}

interface PowerHoldEntry {
  suspension: number;
  display: number;
  sentMode: PowerSaveBlockMode | null;
}

const powerHoldsByBridge = new WeakMap<Goat2DesktopBridge, Map<string, PowerHoldEntry>>();

function holdsForBridge(bridge: Goat2DesktopBridge): Map<string, PowerHoldEntry> {
  let map = powerHoldsByBridge.get(bridge);
  if (!map) {
    map = new Map();
    powerHoldsByBridge.set(bridge, map);
  }
  return map;
}

function desiredPowerMode(entry: PowerHoldEntry): PowerSaveBlockMode | null {
  if (entry.display > 0) return "prevent-display-sleep";
  if (entry.suspension > 0) return "prevent-app-suspension";
  return null;
}

function sendPowerSaveMode(
  bridge: Goat2DesktopBridge,
  key: string,
  mode: PowerSaveBlockMode | null,
): void {
  if (!bridge.setPowerSaveBlock) return;
  try {
    void Promise.resolve(bridge.setPowerSaveBlock(key, mode)).catch(() => undefined);
  } catch {
    // Bridge threw synchronously; ignore so lifecycle cleanup still completes.
  }
}

/**
 * Acquires a ref-counted, per-mode power-save block hold on the desktop bridge; returns an idempotent
 * release function. Mixed-mode holds escalate to `prevent-display-sleep` and cleanly restore
 * `prevent-app-suspension` if a display hold releases while a suspension hold remains active.
 */
export function acquirePowerSaveHold(
  key: string,
  mode: PowerSaveBlockMode,
  bridgeOverride?: Goat2DesktopBridge | null,
): () => void {
  const bridge = bridgeOverride === undefined ? readGoat2DesktopBridge() : bridgeOverride;
  if (!bridge?.setPowerSaveBlock) {
    return () => {};
  }
  const holds = holdsForBridge(bridge);
  let entry = holds.get(key);
  if (!entry) {
    entry = { suspension: 0, display: 0, sentMode: null };
    holds.set(key, entry);
  }
  if (mode === "prevent-display-sleep") entry.display += 1;
  else entry.suspension += 1;

  const next = desiredPowerMode(entry);
  if (next !== entry.sentMode) {
    entry.sentMode = next;
    sendPowerSaveMode(bridge, key, next);
  }

  let released = false;
  return () => {
    if (released) return;
    released = true;
    const current = holds.get(key);
    if (!current) return;
    if (mode === "prevent-display-sleep") current.display = Math.max(0, current.display - 1);
    else current.suspension = Math.max(0, current.suspension - 1);
    const updated = desiredPowerMode(current);
    if (updated === null) {
      holds.delete(key);
    }
    if (updated !== current.sentMode) {
      current.sentMode = updated;
      sendPowerSaveMode(bridge, key, updated);
    }
  };
}

export function resetDesktopBridgesForTest(): void {
  openFileInThreadHandler = null;
}

type DesktopCards = Readonly<Record<string, ThreadCard>>;
type DesktopBots = Readonly<Record<string, BotProfile>>;

export type UseDesktopBridgesOptions = (
  | { readonly cards: DesktopCards }
  | { readonly readCards: () => DesktopCards; readonly hasRunningLocal: boolean }
) & {
  readonly readBots?: () => DesktopBots;
  readonly readPool?: () => PoolSnapshot;
  readonly rows: ReadonlyArray<{ readonly botId: string; readonly threadId: string | null }>;
  readonly activeThreadId: string | null;
  readonly setUi: (patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => void;
  /** The host's cards (and the bot rows built from them) have caught up. Until then open-file and deep-link events
   * wait, because matching them against an empty card map drops the file or sends a bot thread to Threads mode. */
  readonly ready: boolean;
  /** The local host's keepAwakeWhileAgentsWork setting; null while unknown (loading or refused), which holds nothing. */
  readonly keepAwakeWhileAgentsWork: boolean | null;
}

type PendingDesktopEvent =
  | { readonly kind: "deep-link"; readonly threadId: string; readonly panel?: true; readonly panelTab?: string }
  | { readonly kind: "settings-link"; readonly path: string }
  | { readonly kind: "open-file"; readonly filePath: string };

/** A source of the local host's settings (HostClient.watchSettings): null while unknown or refused. */
export interface KeepAwakeSettingsSource {
  watchSettings(cb: (settings: { readonly keepAwakeWhileAgentsWork: boolean } | null) => void): () => void;
}

/** The local host's keepAwakeWhileAgentsWork setting, live from its settings feed (the one Settings > General writes
 * with update_settings); null until the first settings frame, when the host refuses the feed, or while disabled. */
export function useLocalKeepAwakeSetting(source: KeepAwakeSettingsSource | null, enabled: boolean): boolean | null {
  const [value, setValue] = useState<boolean | null>(null);
  // ratchet-allow react-effect-hooks -- subscribes to the local host's settings feed (external store) for keep-awake
  useEffect(() => {
    setValue(null);
    if (!enabled || source === null) return;
    return source.watchSettings((settings) => setValue(settings === null ? null : settings.keepAwakeWhileAgentsWork === true));
  }, [source, enabled]);
  return enabled ? value : null;
}

/**
 * Mounts renderer subscriptions to Wave 1 Electron preload bridges:
 * - `onDeepLink` -> validates threadId and navigates to the target thread (or bot home for a bot session thread)
 * - `onOpenFile` -> validates workspace containment and opens the file in the matching user thread's Files viewer
 * - both queue (newest {@link MAX_PENDING_DESKTOP_EVENTS}) until `ready`, then replay in arrival order
 * - `setPowerSaveBlock` -> holds `prevent-app-suspension` while any local thread is running and keep-awake is on,
 *   releases when idle, when the setting turns off or unknown, or on unmount
 */
export function useDesktopBridges(options: UseDesktopBridgesOptions): void {
  const latestRef = useLatestRef(options);
  const pendingRef = useRef<PendingDesktopEvent[]>([]);
  // Set by the ready effect after it drained the queue, so an event never jumps ahead of older queued ones.
  const deliverRef = useRef(false);
  const handleRef = useRef<((event: PendingDesktopEvent) => void) | null>(null);
  // #5665: the /threads/<id> address this page was opened at, read once (a remount must not lose it).
  const startRef = useRef<ThreadStartPath | null | undefined>(undefined);

  const hasRunningLocal = "cards" in options ? hasActiveLocalRunningThread(options.cards) : options.hasRunningLocal;
  const holdsAwake = hasRunningLocal && options.keepAwakeWhileAgentsWork === true;

  useEffect(() => {
    syncDocumentPlatformAttribute();
    const bridge = readGoat2DesktopBridge();

    const cleanups: Array<() => void> = [];
    const revealWindow = () => {
      if (!bridge) return;
      try {
        void Promise.resolve(bridge.revealWindow?.()).catch(() => undefined);
      } catch {
        // ignore
      }
    };
    const handle = (event: PendingDesktopEvent) => {
      const options = latestRef.current;
      const { setUi } = options;
      const cards = "cards" in options ? options.cards : options.readCards();
      if (event.kind === "deep-link") {
        const bots = options.readBots?.() ?? {};
        const bot = options.rows.find((row) => row.threadId === event.threadId);
        const pool = options.readPool?.();
        // P15: a remote thread docked back from a popout before its card arrived opens on that machine by inference;
        // RemoteThreadPending may move it to the machine locate_thread names, as a link opened in the thread would.
        // #5910: a link to a thread this app does not hold shows not-found, never the new-thread composer.
        const markUnknown = () => {
          if (cards[event.threadId] !== undefined) return;
          if (threadKeyNodeId(event.threadId) !== null) markInferredThreadKey(event.threadId);
          markLinkedThreadKey(event.threadId);
        };
        const host = event.panel || event.panelTab !== undefined ? rightPanelHost() : null;
        if (host) {
          // A tab clicked in another window, saved (web) or handed over (desktop): the thread opens with its panel, a
          // bot's worker too.
          const ref = rightPanelThreadRef(event.threadId);
          const surface = event.panelTab === undefined ? null : decodePanelTab(ref, event.panelTab);
          if (surface) useRightPanelStore.getState().showSurface(ref, surface);
          if (!bot) markUnknown();
          host.openThread(ref);
        } else if (bot && !pool) {
          setUi({ mode: "bots", botId: bot.botId, panelThreadId: null });
        } else {
          markUnknown();
          setUi(openThreadPatch(event.threadId, { cards, bots }, pool));
        }
        revealWindow();
        return;
      }
      if (event.kind === "settings-link") {
        setUi({ mode: "settings", settingsPath: event.path, settingsSearch: {} });
        revealWindow();
        return;
      }
      const match = resolveOpenFileTarget(event.filePath, cards, options.activeThreadId);
      if (match) {
        setUi({ mode: "threads", threadId: match.threadId });
        openFileInThreadPanel({ threadId: match.threadId, relativePath: match.relativePath });
        revealWindow();
      }
    };
    handleRef.current = handle;
    const receive = (event: PendingDesktopEvent) => {
      if (deliverRef.current) {
        handle(event);
        return;
      }
      const pending = pendingRef.current;
      pending.push(event);
      if (pending.length > MAX_PENDING_DESKTOP_EVENTS) pending.splice(0, pending.length - MAX_PENDING_DESKTOP_EVENTS);
    };

    // #5665: a page opened at /threads/<id>[?machine=<node>] (a thread link copied in a browser, the desktop's app-route
    // form) opens that thread like a deep link, and the address goes back to the root with the page's other parameters.
    if (startRef.current === undefined) {
      startRef.current = typeof window === "undefined" ? null : parseThreadStartPath(window.location);
      if (startRef.current !== null) {
        try {
          window.history.replaceState(window.history.state, "", startRef.current.rest);
        } catch {
          // A page that may not rewrite its address still opens the thread.
        }
      }
    }
    const start = startRef.current;
    const startKey = start ? deepLinkThreadKey(start.threadId, start.machineId) : null;
    if (startKey !== null) receive({ kind: "deep-link", threadId: startKey, ...(start?.panel ? { panel: true } : {}) });

    if (!bridge) {
      return () => {
        handleRef.current = null;
        pendingRef.current = [];
      };
    }

    if (bridge.onDeepLink) {
      const unsubscribe = bridge.onDeepLink((event) => {
        if (event.kind === "settings") {
          if (!SETTINGS_DEEP_LINK_PATH_RE.test(event.path)) return;
          // Settings needs no cards: with nothing queued before it, it opens at once, also while the host has not caught
          // up (the place to fix a host that never does). Behind queued links or files it keeps their order: none is lost.
          if (pendingRef.current.length === 0) handle({ kind: "settings-link", path: event.path });
          else receive({ kind: "settings-link", path: event.path });
          return;
        }
        if (event.kind !== "thread") return;
        const asWritten = /^(?:goat|t3)-thread:/i.test(event.url);
        const threadId = deepLinkThreadKey(event.threadId, event.machineId, !asWritten);
        if (threadId === null) return;
        receive({ kind: "deep-link", threadId, ...(event.panelTab === undefined ? {} : { panelTab: event.panelTab }) });
      });
      cleanups.push(unsubscribe);
    }

    if (bridge.onOpenFile) {
      const unsubscribe = bridge.onOpenFile((filePath) => {
        receive({ kind: "open-file", filePath });
      });
      cleanups.push(unsubscribe);
    }

    if (bridge.onSnapShotEvent) {
      const unsubscribe = bridge.onSnapShotEvent((event) => {
        handleIncomingSnapShotEvent(event);
      });
      cleanups.push(unsubscribe);
    }

    if (bridge.getSnapShotState) {
      void refreshSnapShotState(bridge);
    }

    return () => {
      for (const cleanup of cleanups) cleanup();
      handleRef.current = null;
      pendingRef.current = [];
    };
  }, []);

  const ready = options.ready;
  // ratchet-allow react-effect-hooks -- replays desktop IPC events queued before the host's cards caught up
  useEffect(() => {
    if (!ready) return;
    const pending = pendingRef.current;
    pendingRef.current = [];
    const handle = handleRef.current;
    if (handle) for (const event of pending) handle(event);
    deliverRef.current = true;
    return () => {
      deliverRef.current = false;
    };
  }, [ready]);

  useEffect(() => {
    if (!holdsAwake) return;
    return acquirePowerSaveHold(ACTIVE_LOCAL_RUNS_POWER_KEY, "prevent-app-suspension");
  }, [holdsAwake]);
}
