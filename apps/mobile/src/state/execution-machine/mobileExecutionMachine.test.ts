import { draftUsesDefaultMachine } from "../../features/threads/thread-route-state";
import { EnvironmentId } from "@goat2/contracts";
import { describe, expect, it, vi } from "vite-plus/test";
import { remoteMachineKey } from "../../lib/fleetMachineKey";
import {
  mobileExecutionMachines,
  resolveMobileMachine,
  botCreationTarget,
} from "./mobileExecutionMachine";
import { rememberExecutionMachine, lastExecutionMachine } from "../lastExecutionMachine";

const storage = vi.hoisted(() => new Map<string, string>());
vi.mock("../../persistence/hot-shell-store", () => ({
  defaultHotShellKvStore: {
    getStringSync: (key: string) => storage.get(key) ?? null,
    setStringSync: (key: string, value: string) => storage.set(key, value),
  },
}));
const home = EnvironmentId.make("phone-home");
const lab = EnvironmentId.make("lab");
const cloud = remoteMachineKey(home, "cloud");
const envs = [
  { environmentId: home, label: "Studio", connection: { phase: "connected" } },
  { environmentId: lab, label: "Lab", connection: { phase: "connected" } },
];
function catalog(online = true) {
  return mobileExecutionMachines(home, envs, [
    {
      environmentId: home,
      localNodeId: home,
      homeNodeId: "cloud",
      machines: [
        {
          status: {
            machine: { nodeId: "cloud", name: "Cloud" },
            state: online ? "online" : "offline",
          },
        },
        { status: { machine: { nodeId: "lab", name: "Lab" }, state: "online" } },
      ],
    },
  ] as never);
}
describe("mobile new work", () => {
  it("uses the default only for fresh drafts, including an automatically suggested project", () => {
    expect(draftUsesDefaultMachine({})).toBe(true);
    expect(draftUsesDefaultMachine({ environmentId: lab, defaultMachine: true })).toBe(true);
    expect(draftUsesDefaultMachine({ draftId: "restored" })).toBe(false);
    expect(draftUsesDefaultMachine({ pendingTaskId: "queued" })).toBe(false);
    expect(draftUsesDefaultMachine({ environmentId: lab })).toBe(false);
  });
  it("prefers a paired socket for bot creation and refuses fleet-only defaults", () => {
    const list = catalog();
    expect(botCreationTarget(resolveMobileMachine(list, "lab", true, null))).toBe(lab);
    expect(resolveMobileMachine(list, "hub", true, null).environmentId).toBe(cloud);
    expect(botCreationTarget(resolveMobileMachine(list, "cloud", true, null))).toBeNull();
    expect(botCreationTarget(resolveMobileMachine(list, "hub", false, null))).toBeNull();
  });
  it("restores the last thread or bot machine for terminals across restarts, scoped to the primary host", async () => {
    rememberExecutionMachine(home, cloud);
    expect(
      resolveMobileMachine(catalog(), "last", true, lastExecutionMachine(home)).environmentId,
    ).toBe(cloud);
    expect(lastExecutionMachine(lab)).toBeNull();
    rememberExecutionMachine(home, lab);
    vi.resetModules();
    const restarted = await import("../lastExecutionMachine");
    expect(
      resolveMobileMachine(catalog(), undefined, true, restarted.lastExecutionMachine(home))
        .environmentId,
    ).toBe(lab);
    rememberExecutionMachine(home, home);
    expect(lastExecutionMachine(home)).toBeNull();
  });
  it("blocks pending and offline pins but falls back locally for last", () => {
    const list = catalog(false);
    expect(resolveMobileMachine(list, "last", true, "cloud").environmentId).toBe(home);
    expect(resolveMobileMachine(list, "hub", true, null).resolution).toMatchObject({
      kind: "unavailable",
      reason: "offline",
    });
    expect(resolveMobileMachine(list, "gone", true, null).environmentId).toBeNull();
    expect(resolveMobileMachine(list, "last", false, null).environmentId).toBeNull();
  });
});
