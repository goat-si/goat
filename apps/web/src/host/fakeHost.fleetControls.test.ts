import { expect, it, vi } from "vitest";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import type { HostFrame } from "./wire.ts";

it("allows the identity holder's controls while refusing the claimant", async () => {
  vi.useFakeTimers();
  const host = new FakeHost(demoWorld());
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  const local = { nodeId: "demo-local", name: "This device" };
  const holder = { nodeId: "holder", name: "Holder" };
  const claimant = { nodeId: "claimant", name: "Claimant" };
  try {
    await vi.advanceTimersByTimeAsync(0);
    host.showFleetSnapshot({
      machines: [
        { status: { machine: local, state: "online" } },
        ...[holder, claimant].map((machine) => ({ status: { machine, state: "offline", enabled: true, link: { phase: "reconnecting" } } })),
      ],
      alerts: [{ kind: "identity", tone: "destructive", key: "claimant:identity", label: "Claimant", detail: "Refused", machine: claimant, holder }],
    });
    host.send({ type: "subscribe_fleet", subId: "fleet" });
    host.send({ type: "retry_machine", reqId: "claim-retry", clientRequestId: "claim-retry", machine: claimant });
    host.send({ type: "retry_machine", reqId: "holder-retry", clientRequestId: "holder-retry", machine: holder });
    host.send({ type: "set_machine_enabled", reqId: "claim", clientRequestId: "claim", machine: claimant, enabled: false });
    host.send({ type: "set_machine_enabled", reqId: "holder", clientRequestId: "holder", machine: holder, enabled: false });
    await vi.advanceTimersByTimeAsync(0);
    expect(frames.find((f) => f.type === "command_result" && f.reqId === "claim-retry")).toMatchObject({ ok: false });
    expect(frames.find((f) => f.type === "command_result" && f.reqId === "holder-retry")).toMatchObject({ ok: true });
    expect(frames.find((f) => f.type === "command_result" && f.reqId === "claim")).toMatchObject({ ok: false });
    expect(frames.find((f) => f.type === "command_result" && f.reqId === "holder")).toMatchObject({ ok: true });
    const fleet = frames.filter((f) => f.type === "fleet").at(-1);
    expect(fleet?.snapshot.machines[1]?.status).toMatchObject({ enabled: false, link: { phase: "idle" } });
    expect(fleet?.snapshot.machines[2]?.status.enabled).toBe(true);
  } finally {
    host.close();
    vi.useRealTimers();
  }
});
