import { Platform } from "react-native";

import { createLatencyRing, type LatencySummary } from "./latencyRing";
import { attachNavigationPerfTrace, NAVIGATION_PAINT_METHOD } from "./navigationTrace";
import {
  killPart12Flags,
  part12Flags,
  part12Launch,
  readPart12Record,
  restorePart12Flags,
  setPart12FlagOverride,
  setPart12TraceAtLaunch,
  type Part12Flags,
  type Part12Launch,
  type Part12Record,
} from "./part12Flags";
import { perfNow } from "./perfClock";
import { exportPerfReport, isPerfTracingEnabled, resetPerfTrace, setPerfTracingEnabled, type PerfReport } from "./perfTrace";
import type { StressReplayOptions, StressReplayResult, StressReplaySink } from "./stressReplay";

/** The handle a release-device qualification run drives (globalThis.__GOAT_PERF__). */
export interface MobilePerfHarness {
  /** Turns tracing on now; persist also turns it on at every later launch until disabled with persist. */
  readonly enable: (options?: { readonly persist?: boolean }) => void;
  readonly disable: (options?: { readonly persist?: boolean }) => void;
  readonly isEnabled: () => boolean;
  readonly reset: () => void;
  readonly report: (context?: Readonly<Record<string, unknown>>) => PerfReport;
  readonly reportJson: (context?: Readonly<Record<string, unknown>>) => string;
  /** This launch's flags and the record the next launch will read. */
  readonly flags: () => { readonly launch: Part12Launch; readonly nextLaunch: Part12Record };
  readonly setFlag: (name: string, value: string | null) => boolean;
  readonly killFlags: () => void;
  readonly restoreFlags: () => void;
  /**
   * Gaps between consecutive animation frames: about 8.3 ms on a 120 Hz display, 16.7 ms when capped at 60 Hz.
   * The result also becomes the frame cadence later reports carry.
   */
  readonly measureFrameCadence: (frames?: number) => Promise<LatencySummary>;
  /** Replays the deterministic stress workload (seed optional) into sink. */
  readonly replayStress: (
    sink: StressReplaySink,
    options?: StressReplayOptions & { readonly seed?: number },
  ) => Promise<StressReplayResult>;
}

const HARNESS_GLOBAL = "__GOAT_PERF__";
const DETACH_GLOBAL = "__GOAT_PERF_DETACH__";
/** Frames sampled when tracing turns on, so every report says whether the display ran at 120 Hz or was capped. */
const CADENCE_FRAMES = 120;

function reportContext(
  launch: Part12Launch,
  flags: Part12Flags,
  cadence: LatencySummary | null,
): Record<string, unknown> {
  return {
    platform: Platform.OS,
    osVersion: String(Platform.Version),
    dev: typeof __DEV__ !== "undefined" && __DEV__,
    hermes: typeof (globalThis as { HermesInternal?: unknown }).HermesInternal !== "undefined",
    navigationPaintMethod: NAVIGATION_PAINT_METHOD,
    frameCadence:
      cadence === null || cadence.p50 === null
        ? null
        : { frames: cadence.count, p50Ms: cadence.p50, p95Ms: cadence.p95, refreshHz: Math.round(1000 / cadence.p50) },
    part12: { source: launch.source, flags },
  };
}

function measureFrameCadence(frames = 240): Promise<LatencySummary> {
  const gaps = createLatencyRing(frames);
  return new Promise((resolve) => {
    let previous: number | null = null;
    let left = frames + 1;
    const tick = () => {
      const now = perfNow();
      if (previous !== null) gaps.push(now - previous);
      previous = now;
      left -= 1;
      if (left > 0) requestAnimationFrame(tick);
      else resolve(gaps.summary(null));
    };
    requestAnimationFrame(tick);
  });
}

/**
 * Installs the perf harness once per process, at app start and before the navigation container mounts. It resolves
 * this launch's Part 12 flags (one synchronous KV read), turns tracing on when the record asks for it, attaches the
 * root-stack tracer (one boolean check per navigation action while tracing is off) and publishes
 * globalThis.__GOAT_PERF__. Running it again (a module re-run) replaces the previous tracer and handle.
 */
export function installMobilePerfHarness(): MobilePerfHarness {
  const holder = globalThis as { [HARNESS_GLOBAL]?: MobilePerfHarness; [DETACH_GLOBAL]?: () => void };
  holder[DETACH_GLOBAL]?.();
  const launch = part12Launch();
  holder[DETACH_GLOBAL] = attachNavigationPerfTrace();
  let cadence: LatencySummary | null = null;
  const startTracing = () => {
    if (isPerfTracingEnabled()) return;
    setPerfTracingEnabled(true);
    void measureFrameCadence(CADENCE_FRAMES).then((summary) => {
      cadence = summary;
    });
  };
  if (launch.trace) startTracing();
  const context = (extra: Readonly<Record<string, unknown>>) => ({
    ...reportContext(launch, part12Flags(), cadence),
    ...extra,
  });

  const harness: MobilePerfHarness = {
    enable: (options) => {
      startTracing();
      if (options?.persist === true) setPart12TraceAtLaunch(true);
    },
    disable: (options) => {
      setPerfTracingEnabled(false);
      if (options?.persist === true) setPart12TraceAtLaunch(false);
    },
    isEnabled: isPerfTracingEnabled,
    reset: resetPerfTrace,
    report: (extra = {}) => exportPerfReport(context(extra)),
    reportJson: (extra = {}) => JSON.stringify(exportPerfReport(context(extra))),
    flags: () => ({ launch, nextLaunch: readPart12Record() }),
    setFlag: (name, value) => setPart12FlagOverride(name, value),
    killFlags: () => killPart12Flags(),
    restoreFlags: () => restorePart12Flags(),
    measureFrameCadence: async (frames) => {
      const summary = await measureFrameCadence(frames);
      cadence = summary;
      return summary;
    },
    replayStress: (sink, options = {}) => {
      // Loaded on first use: the generator stays off the startup module graph.
      const { createStressWorkload } = require("./stressWorkload") as typeof import("./stressWorkload");
      const { replayStressWorkload } = require("./stressReplay") as typeof import("./stressReplay");
      return replayStressWorkload(createStressWorkload(options.seed), sink, options);
    },
  };
  holder[HARNESS_GLOBAL] = harness;
  return harness;
}
