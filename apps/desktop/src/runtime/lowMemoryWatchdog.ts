// Desktop H-23 low-memory watchdog (PRD Part 5):
// - OS-accurate memory sampling:
//     * macOS: NEVER reads os.freemem() (file cache fills free RAM on healthy Macs); monitors RSS, V8 heap, and Electron working set.
//     * Linux: reads MemAvailable from /proc/meminfo (never os.freemem()) + RSS + V8 heap + Electron working set.
//     * Windows: reads os.freemem() (ullAvailPhys) + RSS + V8 heap + Electron working set.
// - On warning/critical: runs main V8 idle_heap_reclaim, triggers renderer pressure reclaim, and broadcasts
//   "memory:watchdog" over MessagePort RPC so web reclaimers shed caches immediately.
import { readFileSync } from "node:fs";
import { freemem } from "node:os";
import * as v8 from "node:v8";
import type { DesktopMemoryWatchdogEvent, DesktopMemoryWatchdogSeverity } from "../rpc/messagePortRpcProtocol.ts";

export interface LowMemoryWatchdogStatus {
  readonly enabled: boolean;
  readonly severity: DesktopMemoryWatchdogSeverity;
  readonly triggerCount: number;
  readonly lastTriggerAt: number | null;
  readonly lastReason: string | null;
  readonly rssBytes: number;
  readonly heapUsedBytes: number;
  readonly availableMemoryBytes: number | null;
}

export interface LowMemoryWatchdogThresholds {
  readonly availableWarningBytes: number;
  readonly availableCriticalBytes: number;
  readonly rssWarningBytes: number;
  readonly rssCriticalBytes: number;
  readonly workingSetWarningBytes: number;
  readonly workingSetCriticalBytes: number;
  readonly warningCooldownMs: number;
  readonly criticalCooldownMs: number;
}

export const DEFAULT_WATCHDOG_THRESHOLDS: LowMemoryWatchdogThresholds = Object.freeze({
  availableWarningBytes: 512 * 1024 * 1024,
  availableCriticalBytes: 256 * 1024 * 1024,
  rssWarningBytes: 512 * 1024 * 1024,
  rssCriticalBytes: 768 * 1024 * 1024,
  workingSetWarningBytes: 2_048 * 1024 * 1024,
  workingSetCriticalBytes: 3_072 * 1024 * 1024,
  warningCooldownMs: 30_000,
  criticalCooldownMs: 15_000,
});

export interface LowMemoryWatchdogOptions {
  readonly enabled: boolean;
  readonly platform?: NodeJS.Platform;
  readonly intervalMs?: number;
  readonly thresholds?: Partial<LowMemoryWatchdogThresholds>;
  readonly now?: () => number;
  readonly readLinuxMemInfo?: () => string | null;
  readonly readOsFreeMem?: () => number;
  readonly readRssBytes?: () => number;
  readonly readHeapUsedBytes?: () => number;
  readonly readAppWorkingSetBytes?: () => number | null;
  readonly reclaimMainHeap: (reason: string) => { readonly reclaimed: boolean; readonly freedBytes: number };
  readonly reclaimRenderers: (severity: "warning" | "critical") => Promise<number>;
  readonly publishEvent: (event: DesktopMemoryWatchdogEvent) => void;
  readonly log: (line: string) => void;
}

export interface LowMemoryWatchdog {
  evaluateNow(trigger: string): Promise<DesktopMemoryWatchdogEvent>;
  status(): LowMemoryWatchdogStatus;
  dispose(): void;
}

export function lowMemoryWatchdogEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const raw = env.GOAT2_LOW_MEMORY_WATCHDOG?.trim().toLowerCase();
  return raw !== "0" && raw !== "false" && raw !== "off";
}

export function parseLinuxMemAvailableBytes(meminfo: string): number | null {
  const match = /^MemAvailable:\s+(\d+)\s+kB$/mu.exec(meminfo);
  if (!match?.[1]) return null;
  const kib = Number.parseInt(match[1], 10);
  if (!Number.isFinite(kib) || kib < 0) return null;
  return kib * 1024;
}

function defaultReadLinuxMemInfo(): string | null {
  try {
    return readFileSync("/proc/meminfo", "utf8");
  } catch {
    return null;
  }
}

const mib = (bytes: number): string => (bytes / (1024 * 1024)).toFixed(0);

export function createLowMemoryWatchdog(options: LowMemoryWatchdogOptions): LowMemoryWatchdog {
  const platform = options.platform ?? process.platform;
  const now = options.now ?? (() => Date.now());
  const thresholds: LowMemoryWatchdogThresholds = {
    ...DEFAULT_WATCHDOG_THRESHOLDS,
    ...options.thresholds,
  };
  const readLinuxMemInfo = options.readLinuxMemInfo ?? defaultReadLinuxMemInfo;
  const readOsFreeMem = options.readOsFreeMem ?? freemem;
  const readRssBytes = options.readRssBytes ?? (() => process.memoryUsage().rss);
  const readHeapUsedBytes = options.readHeapUsedBytes ?? (() => v8.getHeapStatistics().used_heap_size);
  const readAppWorkingSetBytes = options.readAppWorkingSetBytes ?? (() => null);

  let disposed = false;
  let inProgress = false;
  let lastSeverity: DesktopMemoryWatchdogSeverity = "normal";
  let lastTriggerAt: number | null = null;
  let lastTriggerSeverity: "warning" | "critical" | null = null;
  let lastReason: string | null = null;
  let triggerCount = 0;

  if (!options.enabled) {
    options.log("low-memory watchdog: off (GOAT2_LOW_MEMORY_WATCHDOG=0)");
  }

  const sampleAvailableBytes = (): number | null => {
    if (platform === "darwin") {
      // Never read os.freemem() on macOS: healthy Macs keep free RAM low via purgeable file cache.
      return null;
    }
    if (platform === "linux") {
      const content = readLinuxMemInfo();
      return content === null ? null : parseLinuxMemAvailableBytes(content);
    }
    if (platform === "win32") {
      const free = readOsFreeMem();
      return Number.isFinite(free) && free >= 0 ? free : null;
    }
    return null;
  };

  const classify = (
    availableBytes: number | null,
    rssBytes: number,
    workingSetBytes: number | null,
  ): { readonly severity: DesktopMemoryWatchdogSeverity; readonly reason: string } => {
    const criticalReasons: string[] = [];
    const warningReasons: string[] = [];

    if (availableBytes !== null) {
      if (availableBytes < thresholds.availableCriticalBytes) criticalReasons.push("available_memory_critical");
      else if (availableBytes < thresholds.availableWarningBytes) warningReasons.push("available_memory_low");
    }
    if (rssBytes >= thresholds.rssCriticalBytes) criticalReasons.push("main_rss_critical");
    else if (rssBytes >= thresholds.rssWarningBytes) warningReasons.push("main_rss_high");

    if (workingSetBytes !== null) {
      if (workingSetBytes >= thresholds.workingSetCriticalBytes) criticalReasons.push("working_set_critical");
      else if (workingSetBytes >= thresholds.workingSetWarningBytes) warningReasons.push("working_set_high");
    }

    if (criticalReasons.length > 0) return { severity: "critical", reason: criticalReasons.join(",") };
    if (warningReasons.length > 0) return { severity: "warning", reason: warningReasons.join(",") };
    return { severity: "normal", reason: "ok" };
  };

  const shouldTriggerReclaim = (severity: "warning" | "critical", nowMs: number): boolean => {
    if (lastTriggerAt === null || lastTriggerSeverity === null) return true;
    // Escalating warning -> critical always fires immediately.
    if (severity === "critical" && lastTriggerSeverity === "warning") return true;
    const elapsed = nowMs - lastTriggerAt;
    if (elapsed < 0) return true;
    const cooldown = severity === "critical" ? thresholds.criticalCooldownMs : thresholds.warningCooldownMs;
    return elapsed >= cooldown;
  };

  const evaluateNow = async (trigger: string): Promise<DesktopMemoryWatchdogEvent> => {
    const ts = now();
    const rssBytes = readRssBytes();
    const heapUsedBytes = readHeapUsedBytes();
    const availableMemoryBytes = sampleAvailableBytes();
    const workingSetBytes = readAppWorkingSetBytes();
    const { severity, reason } = classify(availableMemoryBytes, rssBytes, workingSetBytes);
    lastSeverity = severity;

    if (!options.enabled || disposed || severity === "normal") {
      return { severity, reason, ts, rssBytes, heapUsedBytes, availableMemoryBytes, reclaimed: false };
    }
    if (inProgress || !shouldTriggerReclaim(severity, ts)) {
      return { severity, reason, ts, rssBytes, heapUsedBytes, availableMemoryBytes, reclaimed: false };
    }

    inProgress = true;
    lastTriggerAt = ts;
    lastTriggerSeverity = severity;
    lastReason = reason;
    triggerCount += 1;

    let reclaimed = false;
    try {
      const mainRes = options.reclaimMainHeap(`watchdog:${severity}:${trigger}`);
      const rendererCount = await options.reclaimRenderers(severity).catch(() => 0);
      reclaimed = mainRes.reclaimed || rendererCount > 0;
      const event: DesktopMemoryWatchdogEvent = {
        severity,
        reason,
        ts,
        rssBytes,
        heapUsedBytes,
        availableMemoryBytes,
        reclaimed,
      };
      options.publishEvent(event);
      options.log(
        `low-memory watchdog [${severity}] (${reason}, trigger=${trigger}): rss=${mib(rssBytes)} MiB, heap=${mib(heapUsedBytes)} MiB` +
          (availableMemoryBytes !== null ? `, avail=${mib(availableMemoryBytes)} MiB` : "") +
          `, renderers=${rendererCount}`,
      );
      return event;
    } finally {
      inProgress = false;
    }
  };

  const intervalMs = options.intervalMs ?? 60_000;
  let timer: ReturnType<typeof setInterval> | null = null;
  if (options.enabled && intervalMs > 0) {
    timer = setInterval(() => {
      if (!disposed) void evaluateNow("periodic");
    }, intervalMs);
    if (typeof timer.unref === "function") timer.unref();
  }

  return {
    evaluateNow,
    status() {
      return {
        enabled: options.enabled,
        severity: lastSeverity,
        triggerCount,
        lastTriggerAt,
        lastReason,
        rssBytes: readRssBytes(),
        heapUsedBytes: readHeapUsedBytes(),
        availableMemoryBytes: sampleAvailableBytes(),
      };
    },
    dispose() {
      disposed = true;
      if (timer !== null) {
        clearInterval(timer);
        timer = null;
      }
    },
  };
}
