// The registry of bench machines (machines.json). A run on a registered machine records its id; the machine's mode
// decides whether the Part 14 budgets bind (official) or are only reported (trend). An unregistered machine always
// runs trend. A machine is matched by its hardware profile, the same fields diff.ts compares (never a host or user
// name: runs are shared in pull requests).
import { readFileSync } from "node:fs";

import { type MachineProfile, SchemaError } from "./schema.ts";
import { type BenchMode, BENCH_MODES } from "./schema-v2.ts";

export const MACHINES_FILE = new URL("./machines.json", import.meta.url);

export interface MachineMatch {
  readonly os: string;
  readonly arch: string;
  readonly cpuModel: string;
  readonly cpuCount: number;
  readonly memoryMb: number;
}

export interface BenchMachine {
  readonly id: string;
  readonly mode: BenchMode;
  readonly match: MachineMatch;
  readonly notes: string;
}

export interface MachineRegistry {
  readonly schemaVersion: 1;
  readonly machines: readonly BenchMachine[];
}

const ID_RE = /^[a-z0-9][a-z0-9-]{1,62}$/u;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** Validates machines.json: known keys only, unique ids, unique profiles, a mode per machine. */
export function parseMachineRegistry(value: unknown): MachineRegistry {
  if (!isRecord(value)) throw new SchemaError("machines.json: not an object");
  for (const key of Object.keys(value)) if (key !== "schemaVersion" && key !== "machines") throw new SchemaError("machines.json: unknown key " + key);
  if (value.schemaVersion !== 1) throw new SchemaError("machines.json: schemaVersion must be 1");
  if (!Array.isArray(value.machines)) throw new SchemaError("machines.json: machines is not an array");
  const ids = new Set<string>();
  const profiles = new Set<string>();
  const machines = value.machines.map((raw, i): BenchMachine => {
    const where = "machines[" + i + "]";
    if (!isRecord(raw)) throw new SchemaError(where + ": not an object");
    for (const key of Object.keys(raw)) if (!["id", "mode", "match", "notes"].includes(key)) throw new SchemaError(where + ": unknown key " + key);
    if (typeof raw.id !== "string" || !ID_RE.test(raw.id)) throw new SchemaError(where + ".id: lowercase letters, digits and dashes");
    if (ids.has(raw.id)) throw new SchemaError(where + ".id: " + raw.id + " is listed twice");
    ids.add(raw.id);
    if (!BENCH_MODES.includes(raw.mode as BenchMode)) throw new SchemaError(where + ".mode: trend or official");
    if (typeof raw.notes !== "string") throw new SchemaError(where + ".notes: not a string");
    const m = raw.match;
    if (!isRecord(m)) throw new SchemaError(where + ".match: not an object");
    for (const key of Object.keys(m)) if (!["os", "arch", "cpuModel", "cpuCount", "memoryMb"].includes(key)) throw new SchemaError(where + ".match: unknown key " + key);
    for (const key of ["os", "arch", "cpuModel"] as const) {
      if (typeof m[key] !== "string" || m[key] === "") throw new SchemaError(where + ".match." + key + ": not a non-empty string");
    }
    for (const key of ["cpuCount", "memoryMb"] as const) {
      if (typeof m[key] !== "number" || !Number.isInteger(m[key]) || (m[key] as number) <= 0) throw new SchemaError(where + ".match." + key + ": not a whole number > 0");
    }
    const match: MachineMatch = { os: m.os as string, arch: m.arch as string, cpuModel: m.cpuModel as string, cpuCount: m.cpuCount as number, memoryMb: m.memoryMb as number };
    const key = JSON.stringify(match);
    if (profiles.has(key)) throw new SchemaError(where + ".match: the same profile as an earlier machine");
    profiles.add(key);
    return { id: raw.id, mode: raw.mode as BenchMode, match, notes: raw.notes };
  });
  return { schemaVersion: 1, machines };
}

export function readMachineRegistry(file: URL | string = MACHINES_FILE): MachineRegistry {
  return parseMachineRegistry(JSON.parse(readFileSync(file, "utf8")));
}

/** The registered machine whose profile this one is (OS release excluded: an OS update keeps the machine). */
export function matchMachine(registry: MachineRegistry, profile: MachineProfile): BenchMachine | null {
  return (
    registry.machines.find(
      (m) => m.match.os === profile.os && m.match.arch === profile.arch && m.match.cpuModel === profile.cpuModel &&
        m.match.cpuCount === profile.cpuCount && m.match.memoryMb === profile.memoryMb,
    ) ?? null
  );
}

/**
 * The mode a run gets. --official needs a registered machine whose mode is official; anything else is trend. Throws
 * when --official was asked on a machine that cannot give it, naming why.
 */
export function resolveBenchMode(machine: BenchMachine | null, officialAsked: boolean): BenchMode {
  if (!officialAsked) return "trend";
  if (machine === null) throw new Error("--official: this machine is not in scripts/bench/ademark/machines.json");
  if (machine.mode !== "official") throw new Error("--official: machines.json lists " + machine.id + " as a trend machine");
  return "official";
}

