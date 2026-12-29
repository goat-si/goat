import { expect, it, vi } from "vitest";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import { recordHost } from "./__tests__/fakeHostFixtures.ts";

it("allows the identity holder's controls while refusing the claimant", async () => {
  vi.useFakeTimers();
  const host = new FakeHost(demoWorld());
  const { frames, send, result } = recordHost(host);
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
    send("claim-retry", { type: "retry_machine", machine: claimant });
    send("holder-retry", { type: "retry_machine", machine: holder });
    send("claim", { type: "set_machine_enabled", machine: claimant, enabled: false });
    send("holder", { type: "set_machine_enabled", machine: holder, enabled: false });
    await vi.advanceTimersByTimeAsync(0);
    expect(result("claim-retry")).toMatchObject({ ok: false });
    expect(result("holder-retry")).toMatchObject({ ok: true });
    expect(result("claim")).toMatchObject({ ok: false });
    expect(result("holder")).toMatchObject({ ok: true });
    const fleet = frames.filter((f) => f.type === "fleet").at(-1);
    expect(fleet?.snapshot.machines[1]?.status).toMatchObject({ enabled: false, link: { phase: "idle" } });
    expect(fleet?.snapshot.machines[2]?.status.enabled).toBe(true);
  } finally {
    host.close();
    vi.useRealTimers();
  }
});
