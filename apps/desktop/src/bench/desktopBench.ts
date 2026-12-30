// Packaged builds disable the debugger, so drive the normal input path. Use renderer durations
// for typing and response times because IPC receipt timestamps include delivery delays.
import { statSync } from "node:fs";
import { type BenchConfig, benchConfigFromEnv } from "./benchConfig.ts";
import { type BenchMarkData, type BenchMarkName, type BenchSink, formatBenchMark, openBenchSink } from "./benchSink.ts";
import { liveHostPidOf } from "./liveHost.ts";

export type BenchRendererReport =
  | { readonly kind: "usable" }
  | { readonly kind: "focused"; readonly ok: boolean; readonly reason: string }
  | { readonly kind: "thread-created"; readonly sinceSendMs: number }
  | { readonly kind: "first-word"; readonly sinceSendMs: number }
  | { readonly kind: "key-timings"; readonly handlerMs: readonly number[]; readonly frameMs: readonly number[]; readonly missed: number }
  | { readonly kind: "memory"; readonly privateKb: number }
  | { readonly kind: "probe-error"; readonly reason: string };

export type BenchCommand = { readonly op: "focus-composer" } | { readonly op: "flush-keys" } | { readonly op: "sample-memory" };

export interface BenchInputEvent {
  readonly type: "keyDown" | "char" | "keyUp";
  readonly keyCode: string;
}

export interface BenchWindowPort {
  /** webContents.id: renderer reports are taken only from this window. */
  readonly id: number;
  isDestroyed(): boolean;
  send(command: BenchCommand): void;
  sendInput(event: BenchInputEvent): void;
}

export interface BenchProcessMetric {
  readonly workingSetKb: number;
  /** CPU since the previous read, percent of one core (Electron cpu.percentCPUUsage). */
  readonly cpuPct: number;
}

export interface DesktopBenchPorts {
  readonly config: BenchConfig;
  readonly sink: BenchSink;
  readonly now: () => bigint;
  readonly pid: number;
  readonly uptimeMs: () => number;
  readonly appMetrics: () => readonly BenchProcessMetric[];
  readonly setTimer: (run: () => void, ms: number) => void;
  readonly log: (line: string) => void;
}

export interface DesktopBench {
  /** at: when the event happened (process.hrtime.bigint()), when it is not now. */
  mark(name: BenchMarkName, data?: BenchMarkData, at?: bigint): void;
  attachWindow(win: BenchWindowPort): void;
  /** goat2:bench-renderer from a trusted top frame; senderId is the sender's webContents.id. */
  rendererReport(senderId: number, payload: unknown): void;
}

export const BENCH_FIRST_WORD_TEXT = "Reply with one word: hello";
/** The text typing types: long enough for a C8 p99 and an A8 p95 over real keystrokes. */
export const BENCH_TYPING_TEXT = "the quick brown fox jumps over the lazy dog ".repeat(3).trim();
/** Gap between typed keys: a fast typist, and a frame apart at 60 Hz or more. */
export const BENCH_KEY_INTERVAL_MS = 40;
export const BENCH_MAX_TIMINGS = 10_000;

const finiteNonNegative = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v) && v >= 0;
const timingList = (v: unknown): v is number[] => Array.isArray(v) && v.length <= BENCH_MAX_TIMINGS && v.every(finiteNonNegative);

export function parseBenchRendererReport(value: unknown): BenchRendererReport | null {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return null;
  const o = value as Record<string, unknown>;
  switch (o.kind) {
    case "usable":
      return { kind: "usable" };
    case "focused":
      return typeof o.ok === "boolean" ? { kind: "focused", ok: o.ok, reason: typeof o.reason === "string" ? o.reason.slice(0, 200) : "" } : null;
    case "thread-created":
    case "first-word":
      return finiteNonNegative(o.sinceSendMs) ? { kind: o.kind, sinceSendMs: o.sinceSendMs } : null;
    case "key-timings":
      return timingList(o.handlerMs) && timingList(o.frameMs) && finiteNonNegative(o.missed)
        ? { kind: "key-timings", handlerMs: o.handlerMs, frameMs: o.frameMs, missed: o.missed }
        : null;
    case "memory":
      return finiteNonNegative(o.privateKb) ? { kind: "memory", privateKb: o.privateKb } : null;
    case "probe-error":
      return typeof o.reason === "string" ? { kind: "probe-error", reason: o.reason.slice(0, 200) } : null;
    default:
      return null;
  }
}

/** keyDown / char / keyUp for one printable character (Electron accelerator names for the keys that need them). */
export function keyEventsFor(ch: string): BenchInputEvent[] {
  const key = ch === " " ? "Space" : ch;
  return [{ type: "keyDown", keyCode: key }, { type: "char", keyCode: ch }, { type: "keyUp", keyCode: key }];
}

export function createDesktopBench(ports: DesktopBenchPorts): DesktopBench {
  const { config } = ports;
  let win: BenchWindowPort | null = null;
  let usable = false;
  let focused = false;
  let wordSeen = false;
  let keysFlushed = false;
  let idleStarted = false;
  let memoryPending = false;
  let done = false;

  const mark = (name: BenchMarkName, data: BenchMarkData = {}, at?: bigint): void => {
    ports.sink.write(formatBenchMark(name, at ?? ports.now(), ports.pid, data));
  };
  // t and uptimeMs read together: the harness backdates the process' start from them to check clock calibration.
  mark("process-start", { uptimeMs: ports.uptimeMs() });
  const fail = (reason: string): void => {
    if (done) return;
    done = true;
    ports.log("bench: scenario " + config.scenario + " failed: " + reason);
    mark("scenario-error", { reason });
  };
  const send = (command: BenchCommand): void => {
    if (win !== null && !win.isDestroyed()) win.send(command);
  };
  const totals = (): { workingSetKb: number; cpuPct: number } =>
    ports.appMetrics().reduce((sum, m) => ({ workingSetKb: sum.workingSetKb + m.workingSetKb, cpuPct: sum.cpuPct + m.cpuPct }), { workingSetKb: 0, cpuPct: 0 });

  const startIdle = (): void => {
    if (idleStarted || done) return;
    idleStarted = true;
    // The first read starts every process' CPU counter; the read after the window gives the average over it.
    ports.appMetrics();
    ports.setTimer(() => {
      memoryPending = true;
      send({ op: "sample-memory" });
    }, config.idleMs);
  };

  const typeText = (text: string, then: () => void): void => {
    const keys = [...text];
    const next = (i: number): void => {
      if (done) return;
      if (win === null || win.isDestroyed()) return fail("the window closed while typing");
      if (i >= keys.length) return then();
      for (const event of keyEventsFor(keys[i] as string)) win.sendInput(event);
      ports.setTimer(() => next(i + 1), BENCH_KEY_INTERVAL_MS);
    };
    next(0);
  };

  const pressEnter = (): void => {
    if (done) return;
    if (win === null || win.isDestroyed()) return fail("the window closed before sending");
    mark("send");
    win.sendInput({ type: "keyDown", keyCode: "Enter" });
    win.sendInput({ type: "keyUp", keyCode: "Enter" });
  };

  const sampleSoak = (): void => {
    mark("mem-sample", { appWorkingSetKb: totals().workingSetKb });
    ports.setTimer(sampleSoak, config.sampleMs ?? 60_000);
  };

  const onUsable = (): void => {
    if (usable) return;
    usable = true;
    mark("first-usable-window");
    if (config.scenario === "startup") startIdle();
    else if (config.scenario === "soak") sampleSoak();
    else send({ op: "focus-composer" });
  };

  const onFocused = (ok: boolean, reason: string): void => {
    if (focused || done) return;
    focused = true;
    if (!ok) return fail("composer not usable: " + (reason || "no reason"));
    if (config.scenario === "first-word") typeText(BENCH_FIRST_WORD_TEXT, pressEnter);
    else typeText(BENCH_TYPING_TEXT, () => send({ op: "flush-keys" }));
  };

  return {
    mark,
    attachWindow(next) {
      if (win === null) win = next;
    },
    rendererReport(senderId, payload) {
      if (win === null || senderId !== win.id || done) return;
      const report = parseBenchRendererReport(payload);
      if (report === null) {
        ports.log("bench: dropped a malformed renderer report");
        return;
      }
      switch (report.kind) {
        case "usable":
          return onUsable();
        case "focused":
          return onFocused(report.ok, report.reason);
        case "thread-created":
          return mark("thread-created", { sinceSendMs: report.sinceSendMs });
        case "first-word":
          if (wordSeen) return;
          wordSeen = true;
          mark("first-word", { sinceSendMs: report.sinceSendMs });
          return send({ op: "flush-keys" });
        case "key-timings":
          if (keysFlushed) return;
          keysFlushed = true;
          mark("key-timings", { handlerMs: report.handlerMs, frameMs: report.frameMs, missed: report.missed });
          return startIdle();
        case "memory": {
          if (!memoryPending) return;
          memoryPending = false;
          const { workingSetKb, cpuPct } = totals();
          mark("idle-sample", { idleMs: config.idleMs, rendererPrivateKb: report.privateKb, appCpuPct: Math.round(cpuPct * 1000) / 1000, appWorkingSetKb: workingSetKb });
          done = true;
          return mark("scenario-done");
        }
        case "probe-error":
          return fail(report.reason);
      }
    },
  };
}

export function startDesktopBench(
  env: Readonly<Record<string, string | undefined>>,
  context: {
    readonly defaultDataDirs: readonly string[];
    readonly platform: NodeJS.Platform;
    readonly log: (line: string) => void;
    readonly ports: Omit<DesktopBenchPorts, "config" | "sink" | "log">;
    readonly openSink?: typeof openBenchSink;
    readonly liveHostPid?: (dataDir: string) => number | null;
    readonly folderId?: (path: string) => string | null;
  },
): DesktopBench | null {
  const result = benchConfigFromEnv(env, { defaultDataDirs: context.defaultDataDirs, platform: context.platform });
  if (result === null) return null;
  if ("refused" in result) {
    context.log("bench: refused: " + result.refused);
    return null;
  }
  // The folder itself, not its spelling: a symlink, junction or other path to a channel's own data folder is refused,
  // and the scratch folder must already exist (the harness makes it).
  const dataDir = env.GOAT2_DATA_DIR as string;
  const folderId = context.folderId ?? folderIdOf;
  const id = folderId(dataDir);
  if (id === null) {
    context.log("bench: refused: GOAT2_DATA_DIR does not exist");
    return null;
  }
  if (context.defaultDataDirs.some((own) => folderId(own) === id)) {
    context.log("bench: refused: GOAT2_DATA_DIR is a channel's own data folder");
    return null;
  }
  // A data folder a running host serves is someone's live GOAT, not a harness scratch folder.
  const livePid = (context.liveHostPid ?? liveHostPidOf)(dataDir);
  if (livePid !== null) {
    context.log("bench: refused: a running host (pid " + livePid + ") already serves GOAT2_DATA_DIR");
    return null;
  }
  let sink: BenchSink;
  try {
    sink = (context.openSink ?? openBenchSink)(result.config.sinkPath, context.platform, context.log);
  } catch (error) {
    context.log("bench: refused: " + (error instanceof Error ? error.message : String(error)));
    return null;
  }
  context.log("bench: on, scenario " + result.config.scenario + ", idle window " + result.config.idleMs + " ms");
  return createDesktopBench({ ...context.ports, config: result.config, sink, log: context.log });
}

/** "device:inode" of an existing folder (follows symlinks and junctions), or null. */
export function folderIdOf(path: string): string | null {
  try {
    const st = statSync(path, { bigint: true });
    return st.isDirectory() ? st.dev + ":" + st.ino : null;
  } catch {
    return null;
  }
}


