// Electron `will-download` manager for the desktop preview browser (GOAT 2 Wave 2 Lane W2-H: S2-12).
// Pure TypeScript with injectable filesystem/clock ports so every path-sanitization, collision, progress,
// cancellation, and history-retention rule is unit-testable under `node:test`.
import { randomUUID } from "node:crypto";
import { existsSync, mkdirSync } from "node:fs";
import { extname, join } from "node:path";
import type { DesktopPreviewDownloadRecord, DesktopPreviewDownloadState } from "./previewContracts.ts";

export const DEFAULT_MAX_COMPLETED_DOWNLOADS = 200;
const MAX_FILENAME_LENGTH = 180;
const MAX_PRESERVED_EXT_LENGTH = 24;
const MAX_COLLISION_ATTEMPTS = 1_000;

export interface DownloadWebContentsLike {
  readonly id: number;
}

export interface DownloadItemLike {
  getURL(): string;
  getFilename(): string;
  getMimeType(): string;
  getSavePath(): string;
  setSavePath(path: string): void;
  getTotalBytes(): number;
  getReceivedBytes(): number;
  getState(): DesktopPreviewDownloadState;
  cancel(): void;
  on(event: "updated", listener: (event: unknown, state: "progressing" | "interrupted") => void): unknown;
  off(event: "updated", listener: (event: unknown, state: "progressing" | "interrupted") => void): unknown;
  once(
    event: "done",
    listener: (event: unknown, state: "completed" | "cancelled" | "interrupted") => void,
  ): unknown;
  off(
    event: "done",
    listener: (event: unknown, state: "completed" | "cancelled" | "interrupted") => void,
  ): unknown;
}

export interface DownloadSessionLike {
  on(
    event: "will-download",
    listener: (event: unknown, item: DownloadItemLike, webContents: DownloadWebContentsLike) => void,
  ): unknown;
  off(
    event: "will-download",
    listener: (event: unknown, item: DownloadItemLike, webContents: DownloadWebContentsLike) => void,
  ): unknown;
}

export interface BrowserDownloadManagerDeps {
  readonly getDownloadsDir: () => string;
  readonly pathExists?: (filePath: string) => boolean;
  readonly mkdir?: (dir: string) => void;
  readonly now?: () => number;
  readonly maxCompletedHistory?: number;
  readonly log?: (line: string) => void;
}

export interface BrowserDownloadManager {
  readonly installOnSession: (session: DownloadSessionLike) => void;
  readonly listDownloads: () => ReadonlyArray<DesktopPreviewDownloadRecord>;
  readonly getDownload: (id: string) => DesktopPreviewDownloadRecord | undefined;
  readonly cancelDownload: (id: string) => boolean;
  readonly onUpdate: (listener: (record: DesktopPreviewDownloadRecord) => void) => () => void;
  readonly dispose: () => void;
}

/**
 * Sanitizes a browser-supplied download filename: strips path components (`/` and `\`), control/NUL/bidi
 * characters, Windows-illegal characters, and leading/trailing dots and spaces; prevents `..` traversal;
 * caps length while preserving the file extension; falls back to `"download"` if empty.
 */
export const sanitizeDownloadFilename = (raw: string): string => {
  const withoutTrailingSep = raw.replace(/[\\/]+$/g, "");
  const segments = withoutTrailingSep.split(/[\\/]/);
  const base = segments[segments.length - 1] ?? "";
  let cleaned = base
    .replace(/[\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069]/g, "")
    .replace(/[<>:"|?*]/g, "_")
    .replace(/^[.\s]+/, "")
    .replace(/[.\s]+$/, "");

  if (cleaned.length === 0 || cleaned === "." || cleaned === "..") {
    return "download";
  }

  if (cleaned.length > MAX_FILENAME_LENGTH) {
    const dot = cleaned.lastIndexOf(".");
    const ext = dot > 0 ? cleaned.slice(dot) : "";
    if (ext.length > 0 && ext.length <= MAX_PRESERVED_EXT_LENGTH && ext.length < MAX_FILENAME_LENGTH) {
      const stem = cleaned.slice(0, MAX_FILENAME_LENGTH - ext.length).replace(/[.\s]+$/, "");
      cleaned = `${stem.length > 0 ? stem : "download"}${ext}`;
    } else {
      cleaned = cleaned.slice(0, MAX_FILENAME_LENGTH).replace(/[.\s]+$/, "") || "download";
    }
  }

  return cleaned;
};

/**
 * Picks a non-colliding path inside `dir` for `filename` (`report.pdf` -> `report (1).pdf`, etc.),
 * falling back to a random UUID suffix after a bounded number of collision checks.
 */
export const resolveUniqueSavePath = (
  dir: string,
  filename: string,
  exists: (filePath: string) => boolean,
): string => {
  const safeName = sanitizeDownloadFilename(filename);
  const initial = join(dir, safeName);
  if (!exists(initial)) return initial;

  const ext = extname(safeName);
  const hasExt = ext.length > 0 && ext.length < safeName.length;
  const stem = hasExt ? safeName.slice(0, safeName.length - ext.length) : safeName;
  const suffix = hasExt ? ext : "";

  for (let index = 1; index <= MAX_COLLISION_ATTEMPTS; index += 1) {
    const candidate = join(dir, `${stem} (${index})${suffix}`);
    if (!exists(candidate)) return candidate;
  }

  return join(dir, `${stem}-${randomUUID().slice(0, 8)}${suffix}`);
};

interface ActiveDownloadEntry {
  readonly item: DownloadItemLike;
  readonly savePath: string;
  readonly detach: () => void;
}

export function createBrowserDownloadManager(deps: BrowserDownloadManagerDeps): BrowserDownloadManager {
  const pathExists = deps.pathExists ?? existsSync;
  const mkdir =
    deps.mkdir ??
    ((dir: string) => {
      mkdirSync(dir, { recursive: true });
    });
  const now = deps.now ?? (() => Date.now());
  const maxCompletedHistory = Math.max(1, deps.maxCompletedHistory ?? DEFAULT_MAX_COMPLETED_DOWNLOADS);

  let disposed = false;
  const installedSessions = new WeakSet<DownloadSessionLike>();
  const sessionCleanups = new Set<() => void>();
  const records = new Map<string, DesktopPreviewDownloadRecord>();
  const activeDownloads = new Map<string, ActiveDownloadEntry>();
  const reservedPaths = new Set<string>();
  const listeners = new Set<(record: DesktopPreviewDownloadRecord) => void>();

  const emit = (record: DesktopPreviewDownloadRecord): void => {
    for (const listener of [...listeners]) {
      try {
        listener(record);
      } catch (error) {
        deps.log?.(`download listener error: ${String(error)}`);
      }
    }
  };

  const pruneCompletedHistory = (): void => {
    let terminalCount = 0;
    for (const [id, record] of records) {
      if (!activeDownloads.has(id) && record.state !== "progressing") {
        terminalCount += 1;
      }
    }
    if (terminalCount <= maxCompletedHistory) return;
    let toRemove = terminalCount - maxCompletedHistory;
    for (const [id, record] of records) {
      if (toRemove <= 0) break;
      if (activeDownloads.has(id) || record.state === "progressing") continue;
      records.delete(id);
      toRemove -= 1;
    }
  };

  const finalizeDownload = (
    id: string,
    terminalState: "completed" | "cancelled" | "interrupted",
  ): DesktopPreviewDownloadRecord | undefined => {
    const active = activeDownloads.get(id);
    if (active !== undefined) {
      active.detach();
      activeDownloads.delete(id);
      reservedPaths.delete(active.savePath);
    }
    const current = records.get(id);
    if (current === undefined) return undefined;
    const updated: DesktopPreviewDownloadRecord = {
      ...current,
      receivedBytes: active ? active.item.getReceivedBytes() : current.receivedBytes,
      totalBytes: active ? active.item.getTotalBytes() : current.totalBytes,
      savePath: (active ? active.item.getSavePath() : "") || current.savePath,
      state: terminalState,
      completedAt: now(),
    };
    records.set(id, updated);
    pruneCompletedHistory();
    emit(updated);
    return updated;
  };

  const installOnSession = (session: DownloadSessionLike): void => {
    if (disposed || installedSessions.has(session)) return;
    installedSessions.add(session);

    const onWillDownload = (
      _event: unknown,
      item: DownloadItemLike,
      webContents: DownloadWebContentsLike,
    ): void => {
      if (disposed) return;
      const id = randomUUID();
      const filename = sanitizeDownloadFilename(item.getFilename());
      let savePath = item.getSavePath();
      if (savePath.length === 0) {
        const downloadsDir = deps.getDownloadsDir();
        try {
          mkdir(downloadsDir);
        } catch (error) {
          deps.log?.(`download directory creation failed (${downloadsDir}): ${String(error)}`);
        }
        savePath = resolveUniqueSavePath(
          downloadsDir,
          filename,
          (candidate) => reservedPaths.has(candidate) || pathExists(candidate),
        );
        reservedPaths.add(savePath);
        item.setSavePath(savePath);
      }

      const initial: DesktopPreviewDownloadRecord = {
        id,
        url: item.getURL(),
        filename,
        mimeType: item.getMimeType(),
        savePath,
        totalBytes: item.getTotalBytes(),
        receivedBytes: item.getReceivedBytes(),
        state: "progressing",
        startedAt: now(),
        completedAt: null,
        webContentsId: typeof webContents?.id === "number" ? webContents.id : null,
      };
      records.set(id, initial);

      const onUpdated = (_updateEvent: unknown, state: "progressing" | "interrupted"): void => {
        if (disposed || !activeDownloads.has(id)) return;
        const current = records.get(id);
        if (current === undefined) return;
        const updated: DesktopPreviewDownloadRecord = {
          ...current,
          receivedBytes: item.getReceivedBytes(),
          totalBytes: item.getTotalBytes(),
          savePath: item.getSavePath() || current.savePath,
          state: state === "interrupted" ? "interrupted" : "progressing",
        };
        records.set(id, updated);
        emit(updated);
      };

      const onDone = (_doneEvent: unknown, state: "completed" | "cancelled" | "interrupted"): void => {
        if (disposed || !activeDownloads.has(id)) return;
        finalizeDownload(id, state);
      };

      const detach = (): void => {
        item.off("updated", onUpdated);
        item.off("done", onDone);
      };

      activeDownloads.set(id, { item, savePath, detach });
      item.on("updated", onUpdated);
      item.once("done", onDone);
      emit(initial);
    };

    session.on("will-download", onWillDownload);
    sessionCleanups.add(() => {
      session.off("will-download", onWillDownload);
    });
  };

  const cancelDownload = (id: string): boolean => {
    const active = activeDownloads.get(id);
    const current = records.get(id);
    if (active === undefined || current === undefined || current.state !== "progressing") {
      return false;
    }
    active.item.cancel();
    // If `item.cancel()` did not synchronously trigger `"done"`, finalize immediately and detach listeners.
    if (activeDownloads.has(id)) {
      finalizeDownload(id, "cancelled");
    }
    return true;
  };

  const onUpdate = (listener: (record: DesktopPreviewDownloadRecord) => void): (() => void) => {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  };

  const dispose = (): void => {
    if (disposed) return;
    disposed = true;
    for (const cleanup of sessionCleanups) {
      cleanup();
    }
    sessionCleanups.clear();
    for (const active of activeDownloads.values()) {
      active.detach();
    }
    activeDownloads.clear();
    reservedPaths.clear();
    listeners.clear();
  };

  return {
    installOnSession,
    listDownloads: () => [...records.values()],
    getDownload: (id) => records.get(id),
    cancelDownload,
    onUpdate,
    dispose,
  };
}
