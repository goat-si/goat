// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import {
  fallbackNoticeOf,
  fetchControlPlaneHealth,
  fetchFleetDrainStates,
  mergeSnapshotDrainStates,
  mutateFleetDrainState,
  mutateFleetVisibility,
  resolveHostHttpConfig,
  useFleetControlSync,
  type FleetControlSyncResult,
} from "./fleetControlClient.ts";
import { readHostDrainStates } from "./fleetControlMeta.ts";

const sampleSnapshot: FleetSnapshot = {
  machines: [
    {
      status: { machine: { nodeId: "dev-1", name: "Mac Studio" }, state: "online", version: "1" },
      sample: null,
    },
    {
      status: { machine: { nodeId: "dev-2", name: "Build Mini" }, state: "online", version: "1" },
      sample: null,
    },
  ],
};

function jsonResponse(body: unknown, status = 200): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    json: async () => body,
  } as unknown as Response;
}

afterEach(() => {
  delete window.goat2Host;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("fleetControlClient", () => {
  it("sends visibility changes and reads fleet-wide fallback results", async () => {
    const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(jsonResponse({ status: "ok", value: { nodeId: "dev-2", hidden: true } })).mockResolvedValueOnce(jsonResponse({ status: "ok", value: { nodeId: "dev-2", drainState: "cordoned", scope: "outbound_only", fleetWide: false, fallbackReason: "remote_outdated" } }));
    const config = { baseUrl: "http://host", token: "token" };
    await mutateFleetVisibility(config, "dev-2", true, fetchMock);
    expect(fetchMock).toHaveBeenNthCalledWith(1, "http://host/api/fleet/hide", { method: "POST", headers: { Authorization: "Bearer token", "Content-Type": "application/json" }, body: JSON.stringify({ nodeId: "dev-2" }) });
    expect(await mutateFleetDrainState(config, "cordon", "dev-2", fetchMock)).toEqual({ nodeId: "dev-2", drainState: "cordoned", scope: "outbound_only", fleetWide: false, fallbackReason: "remote_outdated" });
  });
  it("resolves host HTTP config from window.goat2Host or query params and returns null in fake-host mode", () => {
    expect(resolveHostHttpConfig(new URL("http://localhost:5173/?fake=demo") as unknown as Location)).toBeNull();

    const fromQuery = resolveHostHttpConfig(
      new URL("http://localhost:5173/?host=ws://127.0.0.1:9123/ws&token=secret-1") as unknown as Location,
    );
    expect(fromQuery).toEqual({ baseUrl: "http://127.0.0.1:9123", token: "secret-1" });

    window.goat2Host = { wsUrl: "wss://host.local:8443/ws", token: "preload-tok" };
    expect(resolveHostHttpConfig()).toEqual({ baseUrl: "https://host.local:8443", token: "preload-tok" });
  });

  it("fetches authenticated drain states from GET /api/fleet/drain-state and degrades gracefully on failure", async () => {
    const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(
      jsonResponse({
        drainStates: { "dev-1": "cordoned", "dev-2": "drained", "dev-3": "bogus" },
        corrupt: false,
      }),
    );

    const res = await fetchFleetDrainStates({ baseUrl: "http://127.0.0.1:8787", token: "tok-1" }, fetchMock);
    expect(fetchMock).toHaveBeenCalledWith("http://127.0.0.1:8787/api/fleet/drain-state", {
      method: "GET",
      headers: { Authorization: "Bearer tok-1" },
    });
    expect(res).toEqual({
      drainStates: { "dev-1": "cordoned", "dev-2": "drained" },
      corrupt: false,
      corruptReason: null,
    });

    const unauthFetch = vi.fn<typeof fetch>().mockResolvedValueOnce(jsonResponse({}, 401));
    expect(await fetchFleetDrainStates({ baseUrl: "http://127.0.0.1:8787", token: "bad" }, unauthFetch)).toBeNull();
  });

  it("parses Rust ControlPlaneHealth from GET /health across disabled, healthy, reconnecting, quorum_lost, and superseded", async () => {
    const disabledFetch = vi.fn<typeof fetch>().mockResolvedValueOnce(
      jsonResponse({ controlPlane: { state: "disabled", isLeader: false, voters: 0, learners: 0 } }),
    );
    expect(
      await fetchControlPlaneHealth({ baseUrl: "http://127.0.0.1:8787", token: "" }, sampleSnapshot.machines, disabledFetch),
    ).toBeNull();

    const reconnectingFetch = vi.fn<typeof fetch>().mockResolvedValueOnce(
      jsonResponse({
        controlPlane: {
          state: "active",
          leaderNodeId: 1,
          leaderMachine: "dev-1",
          isLeader: true,
          voters: 3,
          raftService: { state: "reconnecting", reconnectAttempts: 2, lastError: "pen peer offline" },
        },
      }),
    );
    const reconnecting = await fetchControlPlaneHealth(
      { baseUrl: "http://127.0.0.1:8787", token: "" },
      sampleSnapshot.machines,
      reconnectingFetch,
    );
    expect(reconnecting).toMatchObject({
      state: "reconnecting",
      leaderNodeId: "dev-1",
      leaderName: "Mac Studio",
      voterCount: 3,
      raftServiceHealthy: false,
      error: "pen peer offline",
    });

    const quorumLostFetch = vi.fn<typeof fetch>().mockResolvedValueOnce(
      jsonResponse({
        controlPlane: {
          state: "active",
          leaderNodeId: 1,
          leaderMachine: "dev-1",
          isLeader: true,
          voters: 3,
          controlStatus: {
            quorum: { voters: 3, answering: 1, needed: 2 },
            writes: { state: "paused", reason: "tooFewAnswering" },
          },
        },
      }),
    );
    const quorumLost = await fetchControlPlaneHealth(
      { baseUrl: "http://127.0.0.1:8787", token: "" },
      sampleSnapshot.machines,
      quorumLostFetch,
    );
    expect(quorumLost).toMatchObject({
      state: "quorum_lost",
      hasQuorum: false,
      voterCount: 3,
    });

    const supersededFetch = vi.fn<typeof fetch>().mockResolvedValueOnce(
      jsonResponse({
        controlPlane: {
          state: "superseded",
          supersededBy: "lineage-9",
          isLeader: false,
          voters: 0,
        },
      }),
    );
    const superseded = await fetchControlPlaneHealth(
      { baseUrl: "http://127.0.0.1:8787", token: "" },
      sampleSnapshot.machines,
      supersededFetch,
    );
    expect(superseded).toMatchObject({
      state: "superseded",
      superseded: true,
    });
  });

  it("posts bearer-authenticated drain mutations and throws descriptive errors on refusal", async () => {
    const okFetch = vi.fn<typeof fetch>().mockResolvedValueOnce(
      jsonResponse({ status: "ok", value: { nodeId: "dev-1", drainState: "cordoned" } }),
    );
    const res = await mutateFleetDrainState(
      { baseUrl: "http://127.0.0.1:8787", token: "tok-2" },
      "cordon",
      "dev-1",
      okFetch,
    );
    expect(res).toEqual({ nodeId: "dev-1", drainState: "cordoned" });
    expect(okFetch).toHaveBeenCalledWith("http://127.0.0.1:8787/api/fleet/cordon", {
      method: "POST",
      headers: { Authorization: "Bearer tok-2", "Content-Type": "application/json" },
      body: JSON.stringify({ nodeId: "dev-1" }),
    });

    const errFetch = vi.fn<typeof fetch>().mockResolvedValueOnce(
      jsonResponse({ status: "error", error: { code: "conflict", message: "drain store locked" } }, 409),
    );
    await expect(
      mutateFleetDrainState({ baseUrl: "http://127.0.0.1:8787", token: "tok-2" }, "drain", "dev-1", errFetch),
    ).rejects.toThrow("drain store locked");
  });

  it("caches merged snapshot references via WeakMap when inputs are unchanged", () => {
    const states = { "dev-1": "cordoned" as const };
    const first = mergeSnapshotDrainStates(sampleSnapshot, states);
    const second = mergeSnapshotDrainStates(sampleSnapshot, states);
    expect(first).toBe(second);
    expect(readHostDrainStates(first).get("dev-1")).toBe("cordoned");
  });

  it("wires useFleetControlSync to live endpoints when configured and no-ops in fake-host mode", async () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const latest: { current: FleetControlSyncResult | null } = { current: null };
    function Probe({ snap, live }: { readonly snap: FleetSnapshot | null; readonly live: boolean }) {
      latest.current = useFleetControlSync(snap, live);
      return null;
    }

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);

    // 1. Fake-host mode (no window.goat2Host): no fetch calls, callbacks undefined.
    const spyFetch = vi.spyOn(globalThis, "fetch");
    act(() => {
      root.render(createElement(Probe, { snap: sampleSnapshot, live: true }));
    });
    expect(spyFetch).not.toHaveBeenCalled();
    expect(latest.current?.onCordonMachine).toBeUndefined();
    expect(latest.current?.onDrainMachine).toBeUndefined();

    // 2. Real-host mode: hydrates /api/fleet/drain-state + /health and wires mutations & retry.
    window.goat2Host = { wsUrl: "ws://127.0.0.1:9911/ws", token: "ui-secret" };
    spyFetch.mockImplementation(async (input) => {
      const url = String(input);
      if (url.endsWith("/api/fleet/drain-state")) {
        return jsonResponse({ drainStates: { "dev-1": "cordoned" }, corrupt: false });
      }
      if (url.endsWith("/health")) {
        return jsonResponse({
          controlPlane: {
            state: "active",
            leaderNodeId: 1,
            leaderMachine: "dev-1",
            isLeader: true,
            voters: 3,
            controlStatus: { quorum: { voters: 3, answering: 1, needed: 2 } },
          },
        });
      }
      if (url.endsWith("/api/fleet/uncordon")) {
        return jsonResponse({ status: "ok", value: { nodeId: "dev-1", drainState: "active" } });
      }
      return jsonResponse({}, 404);
    });

    await act(async () => {
      root.render(createElement(Probe, { snap: { ...sampleSnapshot }, live: true }));
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(readHostDrainStates(latest.current?.snapshot ?? null).get("dev-1")).toBe("cordoned");
    expect(latest.current?.controlPlane?.state).toBe("quorum_lost");
    expect(typeof latest.current?.onCordonMachine).toBe("function");
    expect(typeof latest.current?.onDrainMachine).toBe("function");
    expect(typeof latest.current?.onRetryControlPlane).toBe("function");

    await act(async () => {
      await latest.current?.onCordonMachine?.("dev-1", false);
      await Promise.resolve();
    });
    expect(spyFetch).toHaveBeenCalledWith(
      "http://127.0.0.1:9911/api/fleet/uncordon",
      expect.objectContaining({
        method: "POST",
        headers: { Authorization: "Bearer ui-secret", "Content-Type": "application/json" },
      }),
    );

    act(() => {
      root.unmount();
    });
    container.remove();
  });
});

// #4438: a per-host notice only when this machine alone applied the change, worded for its direction.
describe("fallbackNoticeOf", () => {
  it("names each hub-local outcome and stays quiet when the machine itself changed", () => {
    expect(fallbackNoticeOf({ nodeId: "b", drainState: "draining", fleetWide: true, scope: "fleet" })).toBeUndefined();
    expect(fallbackNoticeOf({ nodeId: "b", drainState: "cordoned", fleetWide: false, fallbackReason: "remote_outdated" })).toBe("older");
    expect(fallbackNoticeOf({ nodeId: "b", drainState: "draining", fleetWide: false, fallbackReason: "peer_unreachable" })).toBe("unreachable");
    expect(fallbackNoticeOf({ nodeId: "b", drainState: "active", fleetWide: false, fallbackReason: "peer_unreachable" })).toBe("local_resume");
    expect(fallbackNoticeOf({ nodeId: "b", drainState: "draining", fleetWide: true, localExclusionKept: true })).toBe("local_kept");
  });
});
