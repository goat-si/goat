// Machine decommission client (#4437): request shape, safe defaults, error mapping and the row pill.
import type { MachineDecommissionRecord } from "@goat2/contracts-rs";
import { describe, expect, it, vi } from "vitest";
import {
  decommissionPill,
  defaultDecommissionOptions,
  fetchDecommissions,
  isDecommissionActive,
  normalizeDecommissionOptions,
  requestDecommission,
} from "./fleetDecommissionClient.ts";

const config = { baseUrl: "http://127.0.0.1:4000", token: "tok" };

function record(partial: Partial<MachineDecommissionRecord>): MachineDecommissionRecord {
  return {
    nodeId: "cc-11",
    options: defaultDecommissionOptions(),
    state: "running",
    stages: [],
    dryRun: false,
    createdAtMs: 1,
    updatedAtMs: 2,
    ...partial,
  };
}

function answer(status: number, body: unknown) {
  return vi.fn().mockResolvedValue({ ok: status < 400, status, json: () => Promise.resolve(body) }) as unknown as typeof fetch;
}

describe("fleet decommission client", () => {
  it("defaults wipe nothing and keeps the data folder tied to uninstall and leaving the mesh", () => {
    const d = defaultDecommissionOptions();
    expect(Object.values(d.wipe).some(Boolean)).toBe(false);
    expect(d.powerOff).toBe("none");
    const n = normalizeDecommissionOptions({ ...d, uninstall: false, leaveMesh: false, wipe: { ...d.wipe, goatData: true } });
    expect(n.uninstall).toBe(true);
    expect(n.leaveMesh).toBe(true);
  });

  it("sends a preview as a dry run and a run with the typed confirmation", async () => {
    const fetchImpl = answer(200, { status: "ok", value: { record: record({ dryRun: true, state: "planned" }) } });
    const preview = await requestDecommission(config, "cc-11", defaultDecommissionOptions(), { kind: "preview" }, fetchImpl);
    expect(preview.state).toBe("planned");
    const [url, init] = (fetchImpl as unknown as ReturnType<typeof vi.fn>).mock.calls[0] as [string, RequestInit];
    expect(url).toBe("http://127.0.0.1:4000/api/fleet/decommission");
    expect((init.headers as Record<string, string>).Authorization).toBe("Bearer tok");
    const body = JSON.parse(String(init.body)) as Record<string, unknown>;
    expect(body).toMatchObject({ nodeId: "cc-11", dryRun: true, abort: false });
    expect(body.confirm).toBeUndefined();

    const run = answer(200, { status: "ok", value: { record: record({ state: "waiting" }) } });
    await requestDecommission(config, "cc-11", defaultDecommissionOptions(), { kind: "run", confirm: "cc-11" }, run);
    const runBody = JSON.parse(String(((run as unknown as ReturnType<typeof vi.fn>).mock.calls[0] as [string, RequestInit])[1].body)) as Record<string, unknown>;
    expect(runBody).toMatchObject({ dryRun: false, abort: false, confirm: "cc-11" });
  });

  it("rejects with the host's reason", async () => {
    const refused = answer(400, { status: "error", error: { reason: "confirmation_required", message: "Type the machine's device id." } });
    await expect(
      requestDecommission(config, "cc-11", defaultDecommissionOptions(), { kind: "run", confirm: "x" }, refused),
    ).rejects.toThrow("Type the machine's device id.");
  });

  it("reads the host's records by device id and ignores what is not one", async () => {
    const list = answer(200, { status: "ok", value: { decommissions: [record({ nodeId: "cc-11" }), { nope: true }] } });
    const map = await fetchDecommissions(config, list);
    expect(Object.keys(map ?? {})).toEqual(["cc-11"]);
    expect(await fetchDecommissions(config, answer(401, {}))).toBeNull();
  });

  it("says what a row shows for each state", () => {
    expect(decommissionPill(undefined)).toBeNull();
    expect(decommissionPill(record({ dryRun: true, state: "planned" }))).toBeNull();
    expect(decommissionPill(record({ state: "waiting", activeRuns: 2 }))).toEqual({ key: "fleet.decommission.pill.waiting", count: 2 });
    expect(
      decommissionPill(record({ state: "failed", stages: [{ stage: "wait_runs", status: "failed", reason: "wait_timeout", attempts: 1 }] })),
    ).toEqual({ key: "fleet.decommission.pill.failed", reason: "wait_timeout" });
    expect(decommissionPill(record({ state: "done" }))?.key).toBe("fleet.decommission.pill.done");
    expect(isDecommissionActive("waiting")).toBe(true);
    expect(isDecommissionActive("aborted")).toBe(false);
  });
});
