// Renderer wiring for Wave 1 Electron preload bridges (window.goat2Desktop, apps/desktop/src/preload.cts:166-201):
// - onDeepLink: validates and navigates to goat-thread://v1/<threadId> (bot thread in Bot mode, user thread in Threads mode)
// - onOpenFile: validates containment and opens a workspace file in the matching non-bot thread's right-panel Files viewer
// - setPowerSaveBlock: ref-counted per-mode power-save block while any local (non-fenced, non-remote) thread is running
// - startFileDrag / pickFolder / getPathForFile: thin safe wrappers for renderer surfaces (e.g. V1FilesSurface)
import { useEffect, useRef } from "react";
import type { ThreadCard } from "../host/wire.ts";
import type { UiState } from "../ui-state/uiState.ts";

export interface DesktopThreadDeepLink {
  readonly kind: "thread";
  readonly threadId: string;
  readonly url: string;
}

export type PowerSaveBlockMode = "prevent-app-suspension" | "prevent-display-sleep";

export interface DesktopAvailableEditorsSnapshot {
  readonly editors: ReadonlyArray<string>;
  readonly revealKind: "finder" | "file-explorer" | "files" | null;
}

export interface DesktopOpenInEditorInput {
  readonly path: string;
  readonly editor: string;
  readonly line?: number;
  readonly col?: number;
  readonly projectRoot?: string;
  readonly reveal?: boolean;
}

export interface Goat2DesktopBridge {
  readonly platform?: string;
  readonly revealWindow?: () => Promise<void>;
  readonly getAvailableEditors?: () => Promise<DesktopAvailableEditorsSnapshot>;
  readonly openInEditor?: (input: DesktopOpenInEditorInput) => Promise<void>;
  readonly revealInFinder?: (path: string) => Promise<void>;
  readonly pickFolder?: (options?: { readonly initialPath?: string }) => Promise<string | null>;
  readonly getPathForFile?: (file: File) => string;
  readonly startFileDrag?: (path: string) => Promise<boolean>;
  readonly setPowerSaveBlock?: (key: string, mode: PowerSaveBlockMode | null) => Promise<void>;
  readonly onDeepLink?: (listener: (event: DesktopThreadDeepLink) => void) => () => void;
  readonly onOpenFile?: (listener: (filePath: string) => void) => () => void;
}

export const ACTIVE_LOCAL_RUNS_POWER_KEY = "goat2:active-local-runs";

const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;
const CONTROL_OR_WHITESPACE_RE = /[\s\u0000-\u001f\u007f]/;
const WINDOWS_DRIVE_ABS_RE = /^[A-Za-z]:[\\/]/;
const MAX_THREAD_ID_LENGTH = 256;

export function readGoat2DesktopBridge(): Goat2DesktopBridge | null {
  if (typeof window === "undefined") return null;
  const bridge = (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop;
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

/** True when at least one local (non-forwarded, non-fenced) thread is actively running. */
export function hasActiveLocalRunningThread(cards: Readonly<Record<string, ThreadCard>>): boolean {
  for (const card of Object.values(cards)) {
    if (card.status === "running" && card.fenced == null && card.machine == null) {
      return true;
    }
  }
  return false;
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
    const rawCwd = card.engine.cwd?.trim();
    if (!rawCwd) continue;
    const normalizedCwd = normalizeContainedAbsolutePath(rawCwd);
    if (normalizedCwd === null) continue;

    let relativePath: string | null = null;
    if (normalizedTarget === normalizedCwd) {
      relativePath = null;
    } else {
      const prefix = normalizedCwd.endsWith("/") ? normalizedCwd : `${normalizedCwd}/`;
      if (!normalizedTarget.startsWith(prefix)) continue;
      relativePath = normalizedTarget.slice(prefix.length);
      if (relativePath.length === 0) relativePath = null;
    }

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

/** Registers the right-panel Files opener (installed by the v1 Files surface seam without coupling App.tsx to src/v1). */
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

export interface UseDesktopBridgesOptions {
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly rows: ReadonlyArray<{ readonly botId: string; readonly threadId: string | null }>;
  readonly activeThreadId: string | null;
  readonly setUi: (patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => void;
}

/**
 * Mounts renderer subscriptions to Wave 1 Electron preload bridges:
 * - `onDeepLink` -> validates threadId and navigates to the target thread (or bot home for a bot session thread)
 * - `onOpenFile` -> validates workspace containment and opens the file in the matching user thread's Files viewer
 * - `setPowerSaveBlock` -> holds `prevent-app-suspension` while any local thread is running, releases when idle/unmounted
 */
export function useDesktopBridges(options: UseDesktopBridgesOptions): void {
  const latestRef = useRef(options);
  latestRef.current = options;

  const hasRunningLocal = hasActiveLocalRunningThread(options.cards);

  useEffect(() => {
    const bridge = readGoat2DesktopBridge();
    if (!bridge) return;

    const cleanups: Array<() => void> = [];

    if (bridge.onDeepLink) {
      const unsubscribe = bridge.onDeepLink((event) => {
        if (event.kind !== "thread") return;
        const threadId = sanitizeDeepLinkThreadId(event.threadId);
        if (threadId === null) return;
        const { rows, setUi } = latestRef.current;
        const bot = rows.find((row) => row.threadId === threadId);
        if (bot) {
          setUi({ mode: "bots", botId: bot.botId, panelThreadId: null });
        } else {
          setUi({ mode: "threads", threadId });
        }
        try {
          void Promise.resolve(bridge.revealWindow?.()).catch(() => undefined);
        } catch {
          // ignore
        }
      });
      cleanups.push(unsubscribe);
    }

    if (bridge.onOpenFile) {
      const unsubscribe = bridge.onOpenFile((filePath) => {
        const { cards, activeThreadId, setUi } = latestRef.current;
        const match = resolveOpenFileTarget(filePath, cards, activeThreadId);
        if (match) {
          setUi({ mode: "threads", threadId: match.threadId });
          openFileInThreadPanel({ threadId: match.threadId, relativePath: match.relativePath });
          try {
            void Promise.resolve(bridge.revealWindow?.()).catch(() => undefined);
          } catch {
            // ignore
          }
        }
      });
      cleanups.push(unsubscribe);
    }

    return () => {
      for (const cleanup of cleanups) cleanup();
    };
  }, []);

  useEffect(() => {
    if (!hasRunningLocal) return;
    return acquirePowerSaveHold(ACTIVE_LOCAL_RUNS_POWER_KEY, "prevent-app-suspension");
  }, [hasRunningLocal]);
}
