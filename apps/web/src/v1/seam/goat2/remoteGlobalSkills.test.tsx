// @vitest-environment jsdom
// Another machine's skills in Settings > Skills & MCP: only the newest request's answer is shown (review P2).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { GlobalSkillsInventory, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../../../host/client.ts";
import type { CommandResult } from "../../../host/wire.ts";
import { useRemoteGlobalSkills, type RemoteGlobalSkills } from "./remoteGlobalSkills.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const A: MachineRef = { nodeId: "node-a", name: "Mac A" };
const B: MachineRef = { nodeId: "node-b", name: "Mac B" };
const inv = (name: string): GlobalSkillsInventory => ({ globalSkillsDir: "/s", skills: [{ name, path: `/s/${name}`, scope: "global", enabled: true }] });
const ok = (inventory: GlobalSkillsInventory): CommandResult => ({ type: "command_result", reqId: "r", ok: true, value: { globalSkills: inventory } });

/** A client whose rescans stay pending until the test answers them, in any order. */
function pendingClient() {
  const pending: Array<{ machine: string; resolve: (r: CommandResult) => void }> = [];
  const client = {
    rescanGlobalSkills: (opts: { machine?: MachineRef }) =>
      new Promise<CommandResult>((resolve) => { pending.push({ machine: opts.machine?.nodeId ?? "", resolve }); }),
    removeGlobalSkill: () => new Promise<CommandResult>(() => {}),
  } as unknown as HostClient;
  return { client, pending };
}

const roots: Array<() => void> = [];
afterEach(() => { for (const r of roots.splice(0)) r(); });

function mount(client: HostClient, machine: MachineRef) {
  let latest: RemoteGlobalSkills | null = null;
  const container = document.createElement("div");
  const root = createRoot(container);
  const Probe = ({ m }: { m: MachineRef }) => { latest = useRemoteGlobalSkills(client, m, true); return null; };
  act(() => root.render(<Probe m={machine} />));
  roots.push(() => act(() => root.unmount()));
  return { set: (m: MachineRef) => act(() => root.render(<Probe m={m} />)), get: () => latest! };
}

describe("useRemoteGlobalSkills", () => {
  it("ignores an older answer after A -> B -> A and settles loading", async () => {
    const { client, pending } = pendingClient();
    const view = mount(client, A);
    view.set(B);
    view.set(A);
    expect(pending.map((p) => p.machine)).toEqual(["node-a", "node-b", "node-a"]);
    await act(async () => { pending[2]!.resolve(ok(inv("newest-a"))); });
    await act(async () => { pending[0]!.resolve(ok(inv("old-a"))); pending[1]!.resolve(ok(inv("b"))); });
    expect(view.get().inventory?.skills[0]?.name).toBe("newest-a");
    expect(view.get().loading).toBe(false);
  });

  it("shows the newest of two overlapping rescans whatever order they answer in", async () => {
    const { client, pending } = pendingClient();
    const view = mount(client, B);
    let second: Promise<unknown> = Promise.resolve();
    act(() => { second = view.get().rescan(); });
    await act(async () => { pending[1]!.resolve(ok(inv("second"))); await second; });
    await act(async () => { pending[0]!.resolve(ok(inv("first"))); });
    expect(view.get().inventory?.skills[0]?.name).toBe("second");
  });
});

