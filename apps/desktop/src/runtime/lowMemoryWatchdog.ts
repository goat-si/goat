import { readFileSync } from "node:fs";
import { freemem } from "node:os";
import * as v8 from "node:v8";
import type { DesktopMemoryWatchdogEvent, DesktopMemoryWatchdogSeverity } from "../rpc/messagePortRpcProtocol.ts";

export interface LowMemoryWatchdogStatus {
  readonly enabled: boolean;
  readonly severity: DesktopMemoryWatchdogSeverity;
  readonly sampledSeverity: DesktopMemoryWatchdogSeverity;
  readonly triggerCount: number;
  readonly lastTriggerAt: number | null;
  readonly lastReason: string | null;
  readonly rssBytes: number;
  readonly heapUsedBytes: number;
  readonly availableMemoryBytes: number | null;
  readonly lastAppMemory: AppMemoryReading | null;
}

export interface AppProcessMetricLike {
  readonly pid: number;
  readonly type: string;
  readonly name?: string;
  readonly memory?: { readonly workingSetSize?: number; readonly privateBytes?: number };
}

export interface AppProcessMemory {
  readonly pid: number;
  readonly label: string;
  readonly workingSetBytes: number;
  readonly privateBytes: number | null;
}

export interface AppMemoryReading {
  readonly ts: number;
  readonly workingSetBytes: number;
  readonly privateBytes: number | null;
  readonly privateKnown: number;
  readonly processes: readonly AppProcessMemory[];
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
  readonly maxCooldownMs: number;
  readonly recoveryHoldMs: number;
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
  maxCooldownMs: 300_000,
  recoveryHoldMs: 30_000,
});

const WORSE_GROWTH_RATIO = 1.25;
const PRIVATE_BYTES_WAIT_MS = 500;
const LEVEL_RANK: Readonly<Record<DesktopMemoryWatchdogSeverity, number>> = { normal: 0, warning: 1, critical: 2 };

interface PressureSample {
  readonly reason: string;
  readonly rssBytes: number;
  readonly workingSetBytes: number | null;
  readonly availableBytes: number | null;
}

interface TriggerSeries extends PressureSample {
  readonly count: number;
  readonly lastAt: number;
  lastSeenAt: number;
}

export interface LowMemoryWatchdogOptions {
  readonly enabled: boolean;
  readonly platform?: NodeJS.Platform;
  readonly intervalMs?: number;
  readonly batteryIntervalMs?: number;
  readonly initiallyOnBattery?: boolean;
  readonly thresholds?: Partial<LowMemoryWatchdogThresholds>;
  readonly now?: () => number;
  readonly readLinuxMemInfo?: () => string | null;
  readonly readOsFreeMem?: () => number;
  readonly readRssBytes?: () => number;
  readonly readHeapUsedBytes?: () => number;
  readonly readAppMetrics?: () => readonly AppProcessMetricLike[];
  readonly readPrivateBytes?: (report: (pid: number, bytes: number) => void) => Promise<unknown>;
  readonly reclaimMainHeap: (reason: string) => { readonly reclaimed: boolean; readonly freedBytes: number };
  readonly reclaimRenderers: (severity: "warning" | "critical") => Promise<number>;
  readonly publishEvent: (event: DesktopMemoryWatchdogEvent, kind: "trigger" | "level") => void;
  readonly log: (line: string) => void;
}

export interface LowMemoryWatchdog {
  evaluateNow(trigger: string): Promise<DesktopMemoryWatchdogEvent>;
  setPaused(paused: boolean): void;
  setPowerMode(mode: "ac" | "battery"): void;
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

export function appMemoryReading(ts: number, metrics: readonly AppProcessMetricLike[], privateByPid: ReadonlyMap<number, number>): AppMemoryReading {
  const processes = metrics.map((metric): AppProcessMemory => {
    const own = metric.memory?.privateBytes;
    return {
      pid: metric.pid,
      label: metric.type === "Utility" && metric.name ? metric.name : metric.type,
      workingSetBytes: (metric.memory?.workingSetSize ?? 0) * 1024,
      privateBytes: typeof own === "number" ? own * 1024 : (privateByPid.get(metric.pid) ?? null),
    };
  });
  const known = processes.flatMap((entry) => (entry.privateBytes === null ? [] : [entry.privateBytes]));
  return {
    ts,
    workingSetBytes: processes.reduce((sum, entry) => sum + entry.workingSetBytes, 0),
    privateBytes: known.length === 0 ? null : known.reduce((sum, bytes) => sum + bytes, 0),
    privateKnown: known.length,
    processes,
  };
}

export function describeAppMemory(reading: AppMemoryReading): string {
  const size = (bytes: number | null) => (bytes === null ? "?" : mib(bytes));
  const coverage = reading.privateKnown < reading.processes.length ? ` (${reading.privateKnown} of ${reading.processes.length} processes)` : "";
  const each = reading.processes.map((entry) => `${entry.label}#${entry.pid} ${size(entry.workingSetBytes)}/${size(entry.privateBytes)}`);
  return `workingSet=${mib(reading.workingSetBytes)} MiB, privateBytes=${size(reading.privateBytes)} MiB${coverage}, per process workingSet/private MiB: ${each.join(", ")}`;
}

export interface PrivateBytesWindowLike {
  readonly sender: unknown;
  readonly pid: number;
  send(request: { readonly id: number; readonly op: "private-bytes" }): void;
}

// Uses negative probe IDs (-1, -2, ...) to avoid colliding with idleMemoryReclaimWindow's positive IDs.
export function createWindowPrivateBytesReader<E extends { readonly sender: unknown }>(ports: {
  readonly windows: () => readonly PrivateBytesWindowLike[];
  readonly trusted: (event: E) => boolean;
}) {
  let seq = 0;
  const pending = new Map<number, { readonly sender: unknown; readonly settle: (bytes: number | null) => void }>();
  return {
    read(report: (pid: number, bytes: number) => void): Promise<unknown> {
      const drops: Array<() => void> = [];
      const timer = setTimeout(() => drops.forEach((drop) => drop()), PRIVATE_BYTES_WAIT_MS);
      return Promise.all(
        ports.windows().map(({ sender, pid, send }) => new Promise<void>((resolve) => {
          const id = --seq;
          const settle = (bytes: number | null): void => {
            pending.delete(id);
            if (bytes !== null) report(pid, bytes);
            resolve();
          };
          pending.set(id, { sender, settle });
          drops.push(() => settle(null));
          try {
            send({ id, op: "private-bytes" });
          } catch {
            settle(null);
          }
        })),
      ).finally(() => clearTimeout(timer));
    },
    answer(event: E, payload: unknown): void {
      const { id, privateBytes } = (typeof payload === "object" && payload !== null ? payload : {}) as { id?: unknown; privateBytes?: unknown };
      const request = typeof id === "number" ? pending.get(id) : undefined;
      if (request === undefined || request.sender !== event.sender || !ports.trusted(event)) return;
      request.settle(typeof privateBytes === "number" && Number.isFinite(privateBytes) && privateBytes >= 0 ? privateBytes : null);
    },
  };
}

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
  const readAppMetrics = (): readonly AppProcessMetricLike[] | null => {
    try {
      return options.readAppMetrics?.() ?? null;
    } catch {
      return null;
    }
  };

  let disposed = false;
  let inProgress = false;
  let lastSeverity: DesktopMemoryWatchdogSeverity = "normal";
  let announced: DesktopMemoryWatchdogSeverity = "normal";
  let lowerSince: number | null = null;
  let lastAppMemory: AppMemoryReading | null = null;
  let lastTriggerAt: number | null = null;
  const series: { warning: TriggerSeries | null; critical: TriggerSeries | null } = { warning: null, critical: null };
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

  const gotWorse = (held: TriggerSeries, seen: PressureSample): boolean => {
    const known = held.reason.split(",");
    return (
      seen.reason.split(",").some((part) => !known.includes(part)) ||
      seen.rssBytes >= held.rssBytes * WORSE_GROWTH_RATIO ||
      (seen.workingSetBytes !== null && held.workingSetBytes !== null && seen.workingSetBytes >= held.workingSetBytes * WORSE_GROWTH_RATIO) ||
      (seen.availableBytes !== null && held.availableBytes !== null && seen.availableBytes * WORSE_GROWTH_RATIO <= held.availableBytes)
    );
  };
  const worst = (held: TriggerSeries | null, seen: PressureSample): PressureSample => {
    if (held === null) return seen;
    const pick = (choose: (...values: number[]) => number, a: number | null, b: number | null) => (a === null || b === null ? (a ?? b) : choose(a, b));
    return {
      reason: [...new Set([...held.reason.split(","), ...seen.reason.split(",")])].join(","),
      rssBytes: Math.max(held.rssBytes, seen.rssBytes),
      workingSetBytes: pick(Math.max, held.workingSetBytes, seen.workingSetBytes),
      availableBytes: pick(Math.min, held.availableBytes, seen.availableBytes),
    };
  };

  const takeTrigger = (
    severity: "warning" | "critical",
    nowMs: number,
    seen: PressureSample,
  ): boolean => {
    let held = series[severity];
    // Reset backoff after a full maxCooldownMs lull or wall-clock step-back.
    if (held !== null && (nowMs < held.lastAt || nowMs - held.lastSeenAt >= thresholds.maxCooldownMs)) held = null;
    if (held !== null) held.lastSeenAt = nowMs;
    const base = severity === "critical" ? thresholds.criticalCooldownMs : thresholds.warningCooldownMs;
    const critical = series.critical;
    if (severity === "warning" && critical !== null && nowMs >= critical.lastAt && nowMs - critical.lastAt < base) return false;
    let count = 1;
    if (held !== null) {
      const elapsed = nowMs - held.lastAt;
      if (elapsed < base) return false;
      if (!gotWorse(held, seen)) {
        if (elapsed < Math.min(thresholds.maxCooldownMs, base * 2 ** (held.count - 1))) return false;
        count = held.count + 1;
      }
    }
    series[severity] = { count, lastAt: nowMs, lastSeenAt: nowMs, ...worst(held, seen) };
    return true;
  };

  const takeLevelChange = (severity: DesktopMemoryWatchdogSeverity, nowMs: number): boolean => {
    if (severity === announced) {
      lowerSince = null;
      return false;
    }
    if (LEVEL_RANK[severity] < LEVEL_RANK[announced]) {
      if (lowerSince === null || nowMs < lowerSince) lowerSince = nowMs;
      if (nowMs - lowerSince < thresholds.recoveryHoldMs) return false;
    }
    return true;
  };
  const announce = (event: DesktopMemoryWatchdogEvent, kind: "trigger" | "level"): void => {
    announced = event.severity;
    lowerSince = null;
    options.publishEvent(event, kind);
  };

  const collectAppMemory = async (ts: number, metrics: readonly AppProcessMetricLike[]): Promise<AppMemoryReading> => {
    const privateByPid = new Map<number, number>();
    if (options.readPrivateBytes !== undefined && metrics.some((metric) => metric.memory?.privateBytes === undefined)) {
      let timer: ReturnType<typeof setTimeout> | undefined;
      const waited = new Promise<void>((resolve) => {
        timer = setTimeout(resolve, PRIVATE_BYTES_WAIT_MS);
      });
      try {
        await Promise.race([options.readPrivateBytes((pid, bytes) => void privateByPid.set(pid, bytes)), waited]);
      } catch {
      } finally {
        clearTimeout(timer);
      }
    }
    return appMemoryReading(ts, metrics, privateByPid);
  };

  const evaluateNow = async (trigger: string): Promise<DesktopMemoryWatchdogEvent> => {
    const ts = now();
    const rssBytes = readRssBytes();
    const heapUsedBytes = readHeapUsedBytes();
    const availableMemoryBytes = sampleAvailableBytes();
    const metrics = readAppMetrics();
    const workingSetBytes = metrics === null ? null : metrics.reduce((sum, metric) => sum + (metric.memory?.workingSetSize ?? 0) * 1024, 0);
    const { severity, reason } = classify(availableMemoryBytes, rssBytes, workingSetBytes);
    lastSeverity = severity;

    const seen: DesktopMemoryWatchdogEvent = { severity, reason, ts, rssBytes, heapUsedBytes, availableMemoryBytes, reclaimed: false };
    if (!options.enabled || disposed || inProgress) return seen;
    if (severity === "normal" || !takeTrigger(severity, ts, { reason, rssBytes, workingSetBytes, availableBytes: availableMemoryBytes })) {
      if (takeLevelChange(severity, ts)) {
        const from = announced;
        announce(seen, "level");
        options.log(`low-memory watchdog: level ${from} -> ${severity} (${reason}, trigger=${trigger})`);
      }
      return seen;
    }

    inProgress = true;
    lastTriggerAt = ts;
    lastReason = reason;
    triggerCount += 1;

    let event = seen;
    let rendererCount = 0;
    const appMemory = metrics === null ? null : collectAppMemory(ts, metrics);
    try {
      const mainRes = options.reclaimMainHeap(`watchdog:${severity}:${trigger}`);
      rendererCount = await options.reclaimRenderers(severity).catch(() => 0);
      event = { ...seen, reclaimed: mainRes.reclaimed || rendererCount > 0 };
      announce(event, "trigger");
    } finally {
      inProgress = false;
    }
    const breakdown = appMemory === null ? null : await appMemory;
    if (breakdown !== null) lastAppMemory = breakdown;
    options.log(
      `low-memory watchdog [${severity}] (${reason}, trigger=${trigger}): rss=${mib(rssBytes)} MiB, heap=${mib(heapUsedBytes)} MiB` +
        (availableMemoryBytes !== null ? `, avail=${mib(availableMemoryBytes)} MiB` : "") +
        `, renderers=${rendererCount}` +
        (breakdown === null ? "" : `, ${describeAppMemory(breakdown)}`),
    );
    return event;
  };

  const intervalMs = options.intervalMs ?? 60_000;
  const batteryIntervalMs = Math.max(intervalMs, options.batteryIntervalMs ?? 180_000);
  let paused = false;
  let powerMode: "ac" | "battery" = options.initiallyOnBattery === true ? "battery" : "ac";
  let timer: ReturnType<typeof setInterval> | null = null;
  let activeIntervalMs: number | null = null;

  const stopTimer = (): void => {
    if (timer !== null) {
      clearInterval(timer);
      timer = null;
      activeIntervalMs = null;
    }
  };
  const syncTimer = (): void => {
    if (!options.enabled || disposed || paused || intervalMs <= 0) {
      stopTimer();
      return;
    }
    const desiredMs = powerMode === "battery" ? batteryIntervalMs : intervalMs;
    if (timer !== null && activeIntervalMs === desiredMs) return;
    stopTimer();
    activeIntervalMs = desiredMs;
    timer = setInterval(() => {
      if (!disposed && !paused) void evaluateNow("periodic");
    }, desiredMs);
    if (typeof timer.unref === "function") timer.unref();
  };
  syncTimer();

  return {
    evaluateNow,
    setPaused(nextPaused: boolean) {
      if (paused === nextPaused) return;
      paused = nextPaused;
      syncTimer();
    },
    setPowerMode(nextMode: "ac" | "battery") {
      if (powerMode === nextMode) return;
      powerMode = nextMode;
      syncTimer();
    },
    status() {
      return {
        enabled: options.enabled,
        severity: announced,
        sampledSeverity: lastSeverity,
        triggerCount,
        lastTriggerAt,
        lastReason,
        rssBytes: readRssBytes(),
        heapUsedBytes: readHeapUsedBytes(),
        availableMemoryBytes: sampleAvailableBytes(),
        lastAppMemory,
      };
    },
    dispose() {
      disposed = true;
      stopTimer();
    },
  };
}
