import { readFileSync } from "node:fs";
import { writeFileAtomicGraceful } from "../app/enospcFallback.ts";

export const MIN_MAIN_WINDOW_SIZE = {
  width: 840,
  height: 620,
} as const;
export interface DesktopWindowBounds {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}
export const DEFAULT_MAIN_WINDOW_SIZE = {
  width: 1100,
  height: 780,
} as const;

export interface MainWindowState {
  readonly mainWindowBounds: DesktopWindowBounds | null;
  readonly mainWindowMaximized: boolean;
}

const isInt = (value: unknown): value is number => Number.isInteger(value);

function decodeBounds(value: unknown): DesktopWindowBounds | null {
  if (typeof value !== "object" || value === null) return null;
  const { x, y, width, height } = value as Record<string, unknown>;
  if (!isInt(x) || !isInt(y) || !isInt(width) || !isInt(height)) return null;
  if (width < MIN_MAIN_WINDOW_SIZE.width || height < MIN_MAIN_WINDOW_SIZE.height) return null;
  return { x, y, width, height };
}

export function readMainWindowState(file: string): MainWindowState {
  try {
    const raw = JSON.parse(readFileSync(file, "utf8")) as Record<string, unknown>;
    return {
      mainWindowBounds: decodeBounds(raw.mainWindowBounds),
      mainWindowMaximized: raw.mainWindowMaximized === true,
    };
  } catch {
    return { mainWindowBounds: null, mainWindowMaximized: false };
  }
}

export function writeMainWindowState(file: string, state: MainWindowState): boolean {
  const result = writeFileAtomicGraceful(file, JSON.stringify(state), {
    onDiskFull: () => {
      process.stderr.write("GOAT 2: disk full while saving window state; keeping in-memory state.\n");
    },
  });
  return result.ok;
}
