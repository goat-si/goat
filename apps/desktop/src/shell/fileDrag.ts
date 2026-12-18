// Native OS file drag bridge lifted from GOAT v1 apps/desktop/src/ipc/methods/fileDrag.ts.
// Adapted to plain Node/Electron without Effect services; adds icon fallback when OS file icons fail.
import { rawFs } from "../updates/rawFs.ts";

/** 1x1 transparent PNG data URL fallback when app.getFileIcon fails or returns empty. */
export const FALLBACK_DRAG_ICON_DATA_URL =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

const CONTROL_CHAR_PATTERN = /[\u0000-\u001f\u007f]/;
const WINDOWS_DRIVE_ABSOLUTE_PATTERN = /^[A-Za-z]:[\\/]/;

export interface DragIconLike {
  isEmpty(): boolean;
}

export interface FileDragFs {
  realpath(filePath: string): Promise<string>;
  stat(filePath: string): Promise<{ isFile(): boolean }>;
}

const defaultFileDragFs: FileDragFs = {
  realpath: (filePath) => rawFs.realpath(filePath),
  stat: (filePath) => rawFs.stat(filePath),
};

export function validateFileDragPath(rawPath: unknown, platform: NodeJS.Platform): string | null {
  if (typeof rawPath !== "string") return null;
  const trimmed = rawPath.trim();
  if (trimmed.length === 0 || CONTROL_CHAR_PATTERN.test(trimmed)) return null;
  if (platform === "win32") {
    // Require a local drive-letter absolute path (rejects UNC \\server\share, //server/share,
    // device paths \\?\ / \\.\, and drive-relative C:foo).
    return WINDOWS_DRIVE_ABSOLUTE_PATTERN.test(trimmed) ? trimmed : null;
  }
  // Reject relative paths and POSIX double-slash paths (v1 fileDrag.ts:24-26).
  if (!trimmed.startsWith("/") || trimmed.startsWith("//")) return null;
  return trimmed;
}

export async function executeFileDrag<TIcon extends DragIconLike>(
  rawPath: unknown,
  deps: {
    readonly platform: NodeJS.Platform;
    readonly fs?: FileDragFs;
    readonly getFileIcon: (filePath: string) => Promise<TIcon>;
    readonly fallbackIcon: () => TIcon;
    readonly isSenderStillValid: () => boolean;
    readonly startDrag: (item: { readonly file: string; readonly icon: TIcon }) => void;
  },
): Promise<boolean> {
  const validPath = validateFileDragPath(rawPath, deps.platform);
  if (validPath === null) return false;
  const fs = deps.fs ?? defaultFileDragFs;

  let file: string;
  try {
    file = await fs.realpath(validPath);
    const info = await fs.stat(file);
    if (!info.isFile()) return false;
  } catch {
    return false;
  }

  let icon: TIcon;
  try {
    const candidate = await deps.getFileIcon(file);
    icon = candidate.isEmpty() ? deps.fallbackIcon() : candidate;
  } catch {
    icon = deps.fallbackIcon();
  }

  if (!deps.isSenderStillValid()) return false;
  try {
    deps.startDrag({ file, icon });
    return true;
  } catch {
    return false;
  }
}
