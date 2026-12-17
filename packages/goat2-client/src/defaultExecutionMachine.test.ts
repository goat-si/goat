import { describe, expect, it } from "vitest";
import {
  defaultExecutionMachineOptions,
  encodeDefaultExecutionMachine,
  executionMachineBlocksStart,
  normalizeLastExecutionMachine,
  parseDefaultExecutionMachine,
  resolveDefaultExecutionMachine,
  type ResolveDefaultExecutionMachineInput,
} from "./defaultExecutionMachine.ts";

const machines = [
  { nodeId: "mac-studio", name: "Mac Studio", available: true },
  { nodeId: "win-pc", name: "Windows PC", available: true },
  { nodeId: "mini", name: "Mac mini", available: false },
];
const base: ResolveDefaultExecutionMachineInput = {
  setting: "last",
  settingsKnown: true,
  lastUsedNodeId: null,
  localNodeId: "win-pc",
  hubNodeId: "mac-studio",
  fleetKnown: true,
  machines,
};
const resolve = (over: Partial<ResolveDefaultExecutionMachineInput>) => resolveDefaultExecutionMachine({ ...base, ...over });

describe("parseDefaultExecutionMachine", () => {
  it("reads last, hub and node ids and refuses anything else", () => {
    expect(parseDefaultExecutionMachine("last")).toEqual({ kind: "last" });
    expect(parseDefaultExecutionMachine("hub")).toEqual({ kind: "hub" });
    expect(parseDefaultExecutionMachine("mac-studio")).toEqual({ kind: "machine", nodeId: "mac-studio" });
    for (const bad of ["", "-x", "a b", null, undefined, 3, "x".repeat(257)]) expect(parseDefaultExecutionMachine(bad)).toBeNull();
    expect(encodeDefaultExecutionMachine({ kind: "machine", nodeId: "mini" })).toBe("mini");
    expect(normalizeLastExecutionMachine("bad id")).toBeNull();
  });
});

describe("resolveDefaultExecutionMachine", () => {
  it("waits while settings are unknown", () => {
    expect(resolve({ settingsKnown: false })).toEqual({ kind: "pending", source: null });
  });

  it("last: this machine when unset, the last machine when it can take work, else this machine silently", () => {
    expect(resolve({})).toEqual({ kind: "local", source: "last" });
    expect(resolve({ lastUsedNodeId: "win-pc" })).toEqual({ kind: "local", source: "last" });
    expect(resolve({ lastUsedNodeId: "mac-studio" })).toEqual({ kind: "remote", source: "last", nodeId: "mac-studio", name: "Mac Studio" });
    expect(resolve({ lastUsedNodeId: "mini" })).toEqual({ kind: "local", source: "last" });
    expect(resolve({ lastUsedNodeId: "gone" })).toEqual({ kind: "local", source: "last" });
    expect(resolve({ lastUsedNodeId: "mac-studio", fleetKnown: false })).toEqual({ kind: "pending", source: "last" });
  });

  it("an older host without the setting behaves as last", () => {
    expect(resolve({ setting: undefined, lastUsedNodeId: "mac-studio" })).toMatchObject({ kind: "remote", nodeId: "mac-studio" });
  });

  it("hub: Home when it can take work, this machine when none is set or this is Home, unavailable otherwise", () => {
    expect(resolve({ setting: "hub" })).toEqual({ kind: "remote", source: "hub", nodeId: "mac-studio", name: "Mac Studio" });
    expect(resolve({ setting: "hub", hubNodeId: null })).toEqual({ kind: "local", source: "hub" });
    expect(resolve({ setting: "hub", hubNodeId: "win-pc" })).toEqual({ kind: "local", source: "hub" });
    expect(resolve({ setting: "hub", hubNodeId: "mini" })).toEqual({ kind: "unavailable", source: "hub", nodeId: "mini", name: "Mac mini", reason: "offline" });
    expect(resolve({ setting: "hub", hubNodeId: "gone" })).toEqual({ kind: "unavailable", source: "hub", nodeId: "gone", name: null, reason: "removed" });
    expect(resolve({ setting: "hub", fleetKnown: false })).toEqual({ kind: "pending", source: "hub" });
  });

  it("a pinned machine: remote, local, offline, removed or pending, never another machine", () => {
    expect(resolve({ setting: "mac-studio" })).toMatchObject({ kind: "remote", source: "machine", nodeId: "mac-studio" });
    expect(resolve({ setting: "win-pc" })).toEqual({ kind: "local", source: "machine" });
    expect(resolve({ setting: "mini" })).toEqual({ kind: "unavailable", source: "machine", nodeId: "mini", name: "Mac mini", reason: "offline" });
    expect(resolve({ setting: "gone" })).toEqual({ kind: "unavailable", source: "machine", nodeId: "gone", name: null, reason: "removed" });
    expect(resolve({ setting: "mac-studio", fleetKnown: false })).toEqual({ kind: "pending", source: "machine" });
  });

  it("blocks starting only while pending or unavailable", () => {
    expect(executionMachineBlocksStart(resolve({ setting: "mini" }))).toBe(true);
    expect(executionMachineBlocksStart(resolve({ settingsKnown: false }))).toBe(true);
    expect(executionMachineBlocksStart(resolve({ setting: "mac-studio" }))).toBe(false);
    expect(executionMachineBlocksStart(resolve({ lastUsedNodeId: "mini" }))).toBe(false);
  });
});

describe("defaultExecutionMachineOptions", () => {
  it("lists Last used, Hub, this machine, others by name, then a saved machine that left", () => {
    const options = defaultExecutionMachineOptions({ setting: "gone", localNodeId: "win-pc", localName: "Windows PC", hubNodeId: "mac-studio", machines });
    expect(options.map((o) => [o.value, o.name, o.available, o.missing])).toEqual([
      ["last", null, true, false],
      ["hub", "Mac Studio", true, false],
      ["win-pc", "Windows PC", true, false],
      ["mini", "Mac mini", false, false],
      ["mac-studio", "Mac Studio", true, false],
      ["gone", null, false, true],
    ]);
  });
});
