import { readFileSync, writeFileSync } from "node:fs";

export const GPU_CRASH_WINDOW_MS = 60_000;
export const GPU_CRASH_THRESHOLD = 3;

interface GpuCrashState {
  readonly crashes: readonly number[];
  readonly cpuFallback: boolean;
}

interface GpuCrashStateFs {
  readonly readFileSync: (path: string, encoding: "utf8") => string;
  readonly writeFileSync: (path: string, data: string, options: { readonly mode: number }) => void;
}

const nodeFs: GpuCrashStateFs = { readFileSync, writeFileSync };
const volatileStates = new Map<string, GpuCrashState>();

function readState(path: string, fs: GpuCrashStateFs): GpuCrashState {
  try {
    const parsed = JSON.parse(fs.readFileSync(path, "utf8")) as Partial<GpuCrashState>;
    return {
      crashes: Array.isArray(parsed.crashes) ? parsed.crashes.filter((value): value is number => Number.isFinite(value)) : [],
      cpuFallback: parsed.cpuFallback === true,
    };
  } catch {
    return { crashes: [], cpuFallback: false };
  }
}

function writeState(path: string, state: GpuCrashState, fs: GpuCrashStateFs): boolean {
  try {
    fs.writeFileSync(path, JSON.stringify(state), { mode: 0o600 });
    return true;
  } catch {
    return false;
  }
}

export function shouldDisableHardwareAcceleration(path: string, now = Date.now(), fs = nodeFs): boolean {
  const state = volatileStates.get(path) ?? readState(path, fs);
  return state.cpuFallback || state.crashes.some((at) => now - at <= GPU_CRASH_WINDOW_MS);
}

export function recordGpuCrash(
  path: string,
  now = Date.now(),
  fs = nodeFs,
): { readonly cpuFallback: boolean; readonly relaunch: boolean } {
  const state = volatileStates.get(path) ?? readState(path, fs);
  const crashes = state.crashes.filter((at) => now - at <= GPU_CRASH_WINDOW_MS);
  if (state.cpuFallback) return { cpuFallback: true, relaunch: false };
  crashes.push(now);
  const cpuFallback = crashes.length >= GPU_CRASH_THRESHOLD;
  const nextState = { crashes, cpuFallback };
  volatileStates.set(path, nextState);
  writeState(path, nextState, fs);
  return { cpuFallback, relaunch: cpuFallback };
}

export function isGpuCrash(details: { readonly type?: unknown; readonly reason?: unknown }): boolean {
  if (String(details.type ?? "").toLowerCase() !== "gpu") return false;
  const reason = String(details.reason ?? "").trim().toLowerCase();
  return reason !== "clean-exit" && reason !== "killed";
}

export function installGpuCrashFallback(
  desktopApp: {
    on: (event: "child-process-gone", listener: (event: unknown, details: { readonly type?: unknown; readonly reason?: unknown }) => void) => void;
    relaunch: (options?: { args?: string[] }) => void;
    exit: (code?: number) => void;
  },
  statePath: string,
  relaunchArgs: readonly string[] = [],
): void {
  desktopApp.on("child-process-gone", (_event, details) => {
    if (!isGpuCrash(details)) return;
    if (recordGpuCrash(statePath).relaunch) {
      desktopApp.relaunch({ args: [...relaunchArgs] });
      desktopApp.exit(0);
    }
  });
}
