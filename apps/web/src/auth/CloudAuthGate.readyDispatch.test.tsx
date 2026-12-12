// @vitest-environment jsdom
// #5551 (E2E-macOS): after an account mesh join is approved, the Ready step offers a thread on the machine that approved
// it. The approval names that machine by its Pen node id (qrApproverNodeId, which Pen keeps on the joined status); the
// fleet row bound to that node is the target. A display name never decides: another online machine may share it while the
// approver is offline.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { readLatestFleetFeed } from "../fleet/fleetFeedStore.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { CloudAuthGate } from "./CloudAuthGate.tsx";
import { __resetCloudAccountStoreForTests, buildFakeAccountSnapshot, parseCloudAccountStatus } from "./cloudAccountClient.ts";
import type { CloudAccountStoreSnapshot } from "./cloudAccountCodec.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = "2026-12-13T10:00:00.000Z";
const APPROVER_PEN = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER_PEN = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
let cleanup: (() => void) | null = null;

beforeEach(() => {
  __resetCloudAccountStoreForTests();
  setWebLocaleForTest("en");
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  __resetCloudAccountStoreForTests();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
});

/** The milestone every case asserts after: the host's fleet feed reached this client and the gate rendered with it. */
async function fleetArrived() {
  await act(async () => {
    await vi.waitFor(() => expect(readLatestFleetFeed().snapshot).not.toBeNull());
  });
}

/** This machine first (no path), then remote rows by device id with the Pen node each one is bound to. */
function fleetWith(remotes: ReadonlyArray<{ nodeId: string; name: string; penNodeId: string; online: boolean }>): FleetSnapshot {
  return {
    machines: [
      { status: { machine: { nodeId: "new-mac-device", name: "new-mac" }, state: "online" } },
      ...remotes.map((r) => ({
        status: {
          machine: { nodeId: r.nodeId, name: r.name },
          state: r.online ? ("online" as const) : ("offline" as const),
          path: "relay",
          lastSeenAt: NOW,
        },
        penNodeId: r.penNodeId,
      })),
    ],
  };
}

/** The account status the host reports once Pen finished the join: state joined, with the approval that admitted it. */
function joinedSnapshot(meshJoin: Record<string, unknown>): CloudAccountStoreSnapshot {
  const pending = buildFakeAccountSnapshot("auth-gate-mesh-pending");
  const parsed = parseCloudAccountStatus({
    authenticated: true,
    authGateRequired: false,
    status: "signed_in",
    loginUrl: "https://auth.trygoat.ai",
    providers: { google: "enabled", github: "disabled" },
    account: null,
    earlyAccess: null,
    meshJoin: { state: "joined", meshId: "mesh_a", targetMeshId: "mesh_a", memberCount: 2, ...meshJoin },
  });
  if (!pending.data || !parsed) throw new Error("fixture");
  return { ...pending, data: { ...pending.data, authenticated: true, status: "signed_in", authGateRequired: false, meshJoin: parsed.meshJoin ?? null }, meshJoinCompleted: true };
}

async function mountReady(fleet: FleetSnapshot, snapshot: CloudAccountStoreSnapshot) {
  const fake = new FakeHost(demoWorld(), { now: () => NOW });
  fake.showFleetSnapshot(fleet);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(NOW), desktop: true, build: null }}>
        <CloudAuthGate snapshotOverride={snapshot} />
      </HostProvider>,
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    client.close();
    container.remove();
  };
  await fleetArrived();
  return container;
}

describe("account mesh join Ready step (#5551)", () => {
  it("offers a thread on the approving machine named by its Pen node id", async () => {
    const container = await mountReady(
      fleetWith([{ nodeId: "test-device-approver", name: "studio", penNodeId: APPROVER_PEN, online: true }]),
      joinedSnapshot({ queuedBy: "studio", qrApproverNodeId: APPROVER_PEN }),
    );
    expect(container.querySelector("[data-auth-gate-mesh-ready]")).not.toBeNull();
    const dispatch = container.querySelector("[data-auth-gate-dispatch]");
    expect(dispatch?.getAttribute("data-auth-gate-dispatch")).toBe("test-device-approver");
    expect(dispatch?.textContent).toBe("Start a thread on studio");
  });

  it("never offers a same-name machine while the approver is offline", async () => {
    const container = await mountReady(
      fleetWith([
        { nodeId: "test-device-approver", name: "studio", penNodeId: APPROVER_PEN, online: false },
        { nodeId: "test-device-lookalike", name: "studio", penNodeId: OTHER_PEN, online: true },
      ]),
      joinedSnapshot({ queuedBy: "studio", qrApproverNodeId: APPROVER_PEN }),
    );
    expect(container.querySelector("[data-auth-gate-mesh-ready]")).not.toBeNull();
    expect(container.querySelector("[data-auth-gate-dispatch]")).toBeNull();
    expect(container.querySelector("[data-auth-gate-continue]")?.textContent).toBe("Start first thread");
  });

  it("offers no machine when the approval names none, even if one online machine has the queuing name", async () => {
    const container = await mountReady(
      fleetWith([{ nodeId: "test-device-lookalike", name: "studio", penNodeId: OTHER_PEN, online: true }]),
      joinedSnapshot({ queuedBy: "studio" }),
    );
    expect(container.querySelector("[data-auth-gate-dispatch]")).toBeNull();
    expect(container.querySelector("[data-auth-gate-continue]")?.textContent).toBe("Start first thread");
  });
});
