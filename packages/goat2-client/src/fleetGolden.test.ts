// Shared golden vectors with crates/goat2-client-core: crates/goat2-client-core/tests/fixtures/fleet-projector.json runs
// here through fleet.ts and in Rust through crates/goat2-client-core/tests/fleet_projector_golden.rs.
import type { FleetMachine } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { applyFleetSummaryFrame, createFleetSummaryState, sameFleetMembers, type FleetSummaryFrame } from "./fleet.ts";
import { replaySharedGolden } from "./testing/sharedGolden.test-utils.ts";

const nodeIdOf = (machine: FleetMachine) => machine.status.machine.nodeId;

function replayFrames(input: { readonly frames: readonly FleetSummaryFrame[] }): unknown {
  const state = createFleetSummaryState();
  let before = new Map<string, FleetMachine>();
  return input.frames.map((frame) => {
    const machines = applyFleetSummaryFrame(state, frame)?.machines ?? [];
    const after = new Map(machines.map((machine) => [nodeIdOf(machine), machine]));
    const changed = machines.filter((machine) => {
      const held = before.get(nodeIdOf(machine));
      return held === undefined || !sameFleetMembers([held], [machine]);
    });
    const removed = [...before.keys()].filter((nodeId) => !after.has(nodeId));
    before = after;
    return {
      nodeIds: machines.map(nodeIdOf),
      changed: changed.map(nodeIdOf),
      removed,
      work: Object.fromEntries(machines.map((m) => [nodeIdOf(m), m.work === undefined ? null : [m.work.running, m.work.attention]])),
    };
  });
}

const answers = await replaySharedGolden("tests/fixtures/fleet-projector.json", { frames: replayFrames });

describe("fleet projector golden vectors (shared with crates/goat2-client-core)", () => {
  it.each(answers.map((a) => [a.name, a] as const))("%s", (_name, answer) => {
    expect(answer.actual).toEqual(answer.expected);
  });
});
