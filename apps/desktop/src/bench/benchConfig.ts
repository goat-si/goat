// The driver sends real keystrokes. Require a scratch profile and a harness sink even in signed builds.
import { posix, win32 } from "node:path";

export const BENCH_SCENARIOS = ["startup", "first-word", "typing", "soak"] as const;
export type BenchScenario = (typeof BENCH_SCENARIOS)[number];

/** The idle window before A5b/A6 are read (Part 14: 60 s after going idle). */
export const BENCH_DEFAULT_IDLE_MS = 60_000;
export const BENCH_DEFAULT_SAMPLE_MS = 60_000;

export interface BenchConfig {
  readonly sinkPath: string;
  readonly scenario: BenchScenario;
  readonly idleMs: number;
  /** soak only: memory sample interval. */
  readonly sampleMs: number | null;
}

export type BenchConfigResult = { readonly config: BenchConfig } | { readonly refused: string };

/** Every variable bench mode reads; main deletes them from the host's environment. */
export const BENCH_ENV_NAMES: readonly string[] = ["GOAT2_BENCH", "GOAT2_BENCH_MARKS", "GOAT2_BENCH_SCENARIO", "GOAT2_BENCH_IDLE_MS", "GOAT2_BENCH_SAMPLE_MS"];

const WINDOWS_PIPE = /^\\\\\.\\pipe\\[^\\/]{1,200}$/u;

function intIn(raw: string | undefined, fallback: number, min: number, max: number, name: string): number | string {
  if (raw === undefined || raw === "") return fallback;
  if (!/^\d+$/u.test(raw)) return name + " must be a whole number of milliseconds";
  const n = Number(raw);
  return n >= min && n <= max ? n : name + " must be between " + min + " and " + max;
}

// A null result means no benchmark was requested. Invalid requests carry a refusal reason.
export function benchConfigFromEnv(
  env: Readonly<Record<string, string | undefined>>,
  context: { readonly defaultDataDirs: readonly string[]; readonly platform: NodeJS.Platform },
): BenchConfigResult | null {
  const asked = BENCH_ENV_NAMES.some((name) => env[name] !== undefined);
  if (!asked) return null;
  const path = context.platform === "win32" ? win32 : posix;
  if (env.GOAT2_BENCH !== "1") return { refused: "GOAT2_BENCH=1 is required with the other GOAT2_BENCH_* variables" };
  const sinkPath = env.GOAT2_BENCH_MARKS ?? "";
  if (sinkPath === "") return { refused: "GOAT2_BENCH_MARKS is not set" };
  if (context.platform === "win32" ? !WINDOWS_PIPE.test(sinkPath) : !path.isAbsolute(sinkPath)) {
    return { refused: "GOAT2_BENCH_MARKS must be " + (context.platform === "win32" ? "a \\\\.\\pipe\\ name" : "an absolute path to a FIFO") };
  }
  const dataDir = env.GOAT2_DATA_DIR ?? "";
  if (dataDir === "" || !path.isAbsolute(dataDir)) return { refused: "bench mode needs GOAT2_DATA_DIR set to an absolute scratch folder" };
  // macOS and Windows file systems ignore case by default.
  const key = (p: string): string => (context.platform === "win32" || context.platform === "darwin" ? path.resolve(p).toLowerCase() : path.resolve(p));
  if (context.defaultDataDirs.some((own) => key(own) === key(dataDir))) return { refused: "bench mode never runs in a channel's own data folder" };
  const scenario = env.GOAT2_BENCH_SCENARIO ?? "startup";
  if (!(BENCH_SCENARIOS as readonly string[]).includes(scenario)) return { refused: "GOAT2_BENCH_SCENARIO must be one of " + BENCH_SCENARIOS.join(", ") };
  const idleMs = intIn(env.GOAT2_BENCH_IDLE_MS, BENCH_DEFAULT_IDLE_MS, 10, 600_000, "GOAT2_BENCH_IDLE_MS");
  if (typeof idleMs === "string") return { refused: idleMs };
  const sampleMs = intIn(env.GOAT2_BENCH_SAMPLE_MS, BENCH_DEFAULT_SAMPLE_MS, 10, 3_600_000, "GOAT2_BENCH_SAMPLE_MS");
  if (typeof sampleMs === "string") return { refused: sampleMs };
  return { config: { sinkPath, scenario: scenario as BenchScenario, idleMs, sampleMs: scenario === "soak" ? sampleMs : null } };
}

