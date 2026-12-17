/**
 * Where a new thread, bot or terminal starts (#6216): the host setting `defaultExecutionMachine`
 * ("last" | "hub" | a machine node id) resolved against the fleet a client sees. Shared by web,
 * desktop and mobile. Pure: no DOM, React, Electron or React Native imports.
 *
 * Rules (docs/design/devlog/2026-12-17-default-execution-machine.md, A1):
 * - "last": the machine this client last started new work on; this machine when there is none,
 *   or when that machine is offline or gone (a silent, safe fallback).
 * - "hub": the fleet's Home machine; this machine when no Home is set or this machine is Home.
 * - a node id: that machine.
 * A Hub or pinned machine that cannot take work now is `unavailable`, and anything not known yet is
 * `pending`: callers block Send, Create and Open for both and offer "Use this machine" and
 * "Choose machine"; they never start the work elsewhere on their own.
 */

export const DEFAULT_EXECUTION_MACHINE_LAST = "last";
export const DEFAULT_EXECUTION_MACHINE_HUB = "hub";

export type DefaultExecutionMachineChoice =
  | { readonly kind: "last" }
  | { readonly kind: "hub" }
  | { readonly kind: "machine"; readonly nodeId: string };

/** A machine node id as `MachineRef.nodeId` takes it. */
export function isMachineNodeId(value: unknown): value is string {
  return typeof value === "string" && value.length > 0 && value.length <= 256 && /^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(value);
}

/** The setting's value, or null when it is not one this client can use. */
export function parseDefaultExecutionMachine(raw: unknown): DefaultExecutionMachineChoice | null {
  if (raw === DEFAULT_EXECUTION_MACHINE_LAST) return { kind: "last" };
  if (raw === DEFAULT_EXECUTION_MACHINE_HUB) return { kind: "hub" };
  return isMachineNodeId(raw) ? { kind: "machine", nodeId: raw } : null;
}

export function encodeDefaultExecutionMachine(choice: DefaultExecutionMachineChoice): string {
  return choice.kind === "machine" ? choice.nodeId : choice.kind;
}

/** A stored "last machine" value: a node id, or null for this machine / nothing usable. */
export function normalizeLastExecutionMachine(raw: unknown): string | null {
  return isMachineNodeId(raw) ? raw : null;
}

export interface ExecutionMachineCandidate {
  readonly nodeId: string;
  readonly name: string;
  /** It can take new work now (online and reachable). */
  readonly available: boolean;
}

export interface ResolveDefaultExecutionMachineInput {
  /** The host's `defaultExecutionMachine`; undefined when the host does not report it (older host = "last"). */
  readonly setting: string | null | undefined;
  /** False while the host's settings have not arrived yet. */
  readonly settingsKnown: boolean;
  /** The machine this client last started new work on (null = this machine or none). */
  readonly lastUsedNodeId: string | null;
  /** This machine's node id when known. */
  readonly localNodeId: string | null;
  /** The fleet's Home machine, null when none is set. */
  readonly hubNodeId: string | null;
  /** False until the fleet list has arrived. */
  readonly fleetKnown: boolean;
  /** Other machines (this machine may be listed; it is recognised by localNodeId). */
  readonly machines: ReadonlyArray<ExecutionMachineCandidate>;
}

export type ExecutionMachineSource = "last" | "hub" | "machine";

export type ResolvedExecutionMachine =
  | { readonly kind: "local"; readonly source: ExecutionMachineSource }
  | { readonly kind: "remote"; readonly source: ExecutionMachineSource; readonly nodeId: string; readonly name: string }
  | {
      readonly kind: "unavailable";
      readonly source: "hub" | "machine";
      readonly nodeId: string;
      /** null when the machine is no longer listed. */
      readonly name: string | null;
      readonly reason: "offline" | "removed";
    }
  | { readonly kind: "pending"; readonly source: ExecutionMachineSource | null };

function target(
  source: "hub" | "machine",
  nodeId: string,
  input: ResolveDefaultExecutionMachineInput,
): ResolvedExecutionMachine {
  if (input.localNodeId !== null && nodeId === input.localNodeId) return { kind: "local", source };
  if (!input.fleetKnown) return { kind: "pending", source };
  const machine = input.machines.find((m) => m.nodeId === nodeId);
  if (machine === undefined) return { kind: "unavailable", source, nodeId, name: null, reason: "removed" };
  if (!machine.available) return { kind: "unavailable", source, nodeId, name: machine.name, reason: "offline" };
  return { kind: "remote", source, nodeId, name: machine.name };
}

export function resolveDefaultExecutionMachine(input: ResolveDefaultExecutionMachineInput): ResolvedExecutionMachine {
  if (!input.settingsKnown) return { kind: "pending", source: null };
  // An older host does not report the setting; a value this client cannot read counts as the default too.
  const choice = parseDefaultExecutionMachine(input.setting ?? DEFAULT_EXECUTION_MACHINE_LAST) ?? { kind: "last" as const };
  switch (choice.kind) {
    case "last": {
      const last = normalizeLastExecutionMachine(input.lastUsedNodeId);
      if (last === null || last === input.localNodeId) return { kind: "local", source: "last" };
      if (!input.fleetKnown) return { kind: "pending", source: "last" };
      const machine = input.machines.find((m) => m.nodeId === last && m.available);
      return machine === undefined ? { kind: "local", source: "last" } : { kind: "remote", source: "last", nodeId: machine.nodeId, name: machine.name };
    }
    case "hub":
      if (!input.fleetKnown) return { kind: "pending", source: "hub" };
      return input.hubNodeId === null ? { kind: "local", source: "hub" } : target("hub", input.hubNodeId, input);
    case "machine":
      return target("machine", choice.nodeId, input);
  }
}

/** Send, Create and Open wait (or need an explicit pick) while the default is not settled or cannot take work. */
export function executionMachineBlocksStart(resolved: ResolvedExecutionMachine): boolean {
  return resolved.kind === "pending" || resolved.kind === "unavailable";
}

export interface DefaultExecutionMachineOption {
  /** The value to save. */
  readonly value: string;
  readonly kind: "last" | "hub" | "machine";
  readonly nodeId: string | null;
  /** Machine name; for "hub" the Home machine's name when known. null when unknown. */
  readonly name: string | null;
  readonly isLocal: boolean;
  readonly available: boolean;
  /** The saved machine is not in the fleet any more (listed so the person can see and change it). */
  readonly missing: boolean;
}

/** The Settings picker: Last used, Hub, this machine, the other machines by name, then a saved machine that left. */
export function defaultExecutionMachineOptions(input: {
  readonly setting: string | null | undefined;
  readonly localNodeId: string | null;
  readonly localName: string;
  readonly hubNodeId: string | null;
  readonly machines: ReadonlyArray<ExecutionMachineCandidate>;
}): DefaultExecutionMachineOption[] {
  const byId = new Map(input.machines.map((m) => [m.nodeId, m] as const));
  const hub = input.hubNodeId === null ? null : input.hubNodeId === input.localNodeId ? { name: input.localName, available: true } : byId.get(input.hubNodeId) ?? null;
  const options: DefaultExecutionMachineOption[] = [
    { value: DEFAULT_EXECUTION_MACHINE_LAST, kind: "last", nodeId: null, name: null, isLocal: false, available: true, missing: false },
    {
      value: DEFAULT_EXECUTION_MACHINE_HUB,
      kind: "hub",
      nodeId: input.hubNodeId,
      name: hub?.name ?? null,
      isLocal: input.hubNodeId !== null && input.hubNodeId === input.localNodeId,
      available: input.hubNodeId === null || (hub?.available ?? false),
      missing: false,
    },
  ];
  if (input.localNodeId !== null) {
    options.push({ value: input.localNodeId, kind: "machine", nodeId: input.localNodeId, name: input.localName, isLocal: true, available: true, missing: false });
  }
  const others = input.machines
    .filter((m) => m.nodeId !== input.localNodeId)
    .slice()
    .sort((a, b) => a.name.localeCompare(b.name) || a.nodeId.localeCompare(b.nodeId));
  for (const m of others) {
    options.push({ value: m.nodeId, kind: "machine", nodeId: m.nodeId, name: m.name, isLocal: false, available: m.available, missing: false });
  }
  const saved = parseDefaultExecutionMachine(input.setting);
  if (saved?.kind === "machine" && !options.some((o) => o.value === saved.nodeId)) {
    options.push({ value: saved.nodeId, kind: "machine", nodeId: saved.nodeId, name: null, isLocal: false, available: false, missing: true });
  }
  return options;
}
