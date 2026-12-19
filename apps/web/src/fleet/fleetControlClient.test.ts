// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import {
  fallbackNoticeOf,
  FLEET_DRAINING_REFRESH_MS,
  fetchControlPlaneHealth,
  fetchFleetDrainStates,
  mergeSnapshotDrainStates,
  mutateFleetDrainState,
  mutateFleetHome,
  mutateFleetVisibility,
  mutateFleetVoters,
  resolveHostHttpConfig,
  stepDownFleetHome,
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
  vi.useRealTimers();
  vi.restoreAllMocks();
});

async function flushHostIo(): Promise<void> {
  for (let i = 0; i < 12; i += 1) {
    await Promise.resolve();
  }
}

interface ProbeHarness {
  readonly latest: { current: FleetControlSyncResult | null };
  readonly render: (snap: FleetSnapshot | null) => Promise<void>;
  readonly unmount: () => void;
}

function mountSyncProbe(): ProbeHarness {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const latest: { current: FleetControlSyncResult | null } = { current: null };
  function Probe({ snap }: { readonly snap: FleetSnapshot | null }) {
    latest.current = useFleetControlSync(snap, true);
    return null;
  }
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  return {
    latest,
    render: async (snap) => {
      await act(async () => {
        root.render(createElement(Probe, { snap }));
        await flushHostIo();
      });
    },
    unmount: () => {
      act(() => root.unmount());
      container.remove();
    },
  };
}

/** A live-host fetch stand-in that keeps one machine's drain state and answers the fleet routes like the host does. */
function fakeFleetHost(initial: Record<string, string>) {
  const states: Record<string, string> = { ...initial };
  const calls: string[] = [];
  let activeRuns = 0;
  const fetchImpl = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const url = String(input);
    const route = url.replace(/^https?:\/\/[^/]+/u, "");
    calls.push(route);
    if (route === "/api/fleet/drain-state") return jsonResponse({ drainStates: { ...states }, corrupt: false });
    if (route === "/health") return jsonResponse({ controlPlane: { state: "disabled", isLeader: false, voters: 0 } });
    if (route === "/api/fleet/complete-drain") {
      const { nodeId } = JSON.parse(String(init?.body)) as { nodeId: string };
      if (activeRuns > 0) {
        return jsonResponse(
          {
            status: "error",
            error: {
              code: "failed_precondition",
              reason: "active_runs_remaining",
              message: `Cannot complete drain while ${activeRuns} active run(s) remain.`,
              retryable: true,
            },
          },
          409,
        );
      }
      states[nodeId] = "drained";
      return jsonResponse({ status: "ok", value: { nodeId, drainState: "drained", acceptingPlacements: false } });
    }
    return jsonResponse({}, 404);
  };
  return {
    states,
    calls,
    fetchImpl,
    setActiveRuns: (n: number) => {
      activeRuns = n;
    },
  };
}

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

    const fromHash = resolveHostHttpConfig(
      new URL("http://localhost:5173/?host=ws://127.0.0.1:9123/ws#token=hash-secret-2") as unknown as Location,
    );
    expect(fromHash).toEqual({ baseUrl: "http://127.0.0.1:9123", token: "hash-secret-2" });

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

  it("finishes a drain through POST /api/fleet/complete-drain and keeps draining when the host refuses", async () => {
    window.goat2Host = { wsUrl: "ws://127.0.0.1:9911/ws", token: "ui-secret" };
    const host = fakeFleetHost({ "dev-1": "draining" });
    const spyFetch = vi.spyOn(globalThis, "fetch").mockImplementation(host.fetchImpl);
    const probe = mountSyncProbe();
    await probe.render(sampleSnapshot);
    expect(readHostDrainStates(probe.latest.current?.snapshot ?? null).get("dev-1")).toBe("draining");
    expect(typeof probe.latest.current?.onCompleteDrain).toBe("function");

    // The host refuses while runs are active: the promise rejects with the host's message and state stays draining.
    host.setActiveRuns(2);
    let refusal: unknown = null;
    await act(async () => {
      await probe.latest.current?.onCompleteDrain?.("dev-1").catch((err: unknown) => {
        refusal = err;
      });
      await flushHostIo();
    });
    expect(refusal).toBeInstanceOf(Error);
    expect((refusal as Error).message).toBe("Cannot complete drain while 2 active run(s) remain.");
    expect(readHostDrainStates(probe.latest.current?.snapshot ?? null).get("dev-1")).toBe("draining");

    host.setActiveRuns(0);
    await act(async () => {
      await probe.latest.current?.onCompleteDrain?.("dev-1");
      await flushHostIo();
    });
    expect(spyFetch).toHaveBeenCalledWith("http://127.0.0.1:9911/api/fleet/complete-drain", {
      method: "POST",
      headers: { Authorization: "Bearer ui-secret", "Content-Type": "application/json" },
      body: JSON.stringify({ nodeId: "dev-1" }),
    });
    expect(readHostDrainStates(probe.latest.current?.snapshot ?? null).get("dev-1")).toBe("drained");
    probe.unmount();
  });

  it("refreshes drain states on a bounded interval only while a machine is draining", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "setTimeout", "clearTimeout"] });
    window.goat2Host = { wsUrl: "ws://127.0.0.1:9911/ws", token: "ui-secret" };
    const host = fakeFleetHost({ "dev-1": "draining" });
    vi.spyOn(globalThis, "fetch").mockImplementation(host.fetchImpl);
    const drainStateFetches = () => host.calls.filter((route) => route === "/api/fleet/drain-state").length;
    const probe = mountSyncProbe();
    await probe.render(sampleSnapshot);
    expect(drainStateFetches()).toBe(1);

    // Still draining: each interval asks the host again.
    await act(async () => {
      vi.advanceTimersByTime(FLEET_DRAINING_REFRESH_MS);
      await flushHostIo();
    });
    expect(drainStateFetches()).toBe(2);
    expect(readHostDrainStates(probe.latest.current?.snapshot ?? null).get("dev-1")).toBe("draining");

    // The host finishes the drain on its own: the next tick shows drained without a manual refresh.
    host.states["dev-1"] = "drained";
    await act(async () => {
      vi.advanceTimersByTime(FLEET_DRAINING_REFRESH_MS);
      await flushHostIo();
    });
    expect(drainStateFetches()).toBe(3);
    expect(readHostDrainStates(probe.latest.current?.snapshot ?? null).get("dev-1")).toBe("drained");

    // Nothing drains any more: the interval is cleared.
    await act(async () => {
      vi.advanceTimersByTime(FLEET_DRAINING_REFRESH_MS * 3);
      await flushHostIo();
    });
    expect(drainStateFetches()).toBe(3);
    probe.unmount();

    // Unmount clears a running interval too.
    host.states["dev-1"] = "draining";
    const second = mountSyncProbe();
    await second.render({ ...sampleSnapshot });
    const before = drainStateFetches();
    second.unmount();
    await act(async () => {
      vi.advanceTimersByTime(FLEET_DRAINING_REFRESH_MS * 3);
      await flushHostIo();
    });
    expect(drainStateFetches()).toBe(before);
  });
});

describe("mutateFleetHome & stepDownFleetHome", () => {
  it("posts bearer-authenticated Hub changes with confirmations and surfaces host refusals", async () => {
    const rejected = vi.fn<typeof fetch>().mockResolvedValueOnce(
      jsonResponse(
        {
          status: "error",
          error: { code: "failed_precondition", reason: "confirm_switch_required", message: "Confirm switching Hub" },
        },
        409,
      ),
    );
    await expect(
      mutateFleetHome({ baseUrl: "http://127.0.0.1:8787", token: "tok" }, "dev-2", {}, rejected),
    ).rejects.toThrow("Confirm switching Hub");

    const okHomeFetch = vi.fn<typeof fetch>().mockResolvedValueOnce(
      jsonResponse({
        status: "ok",
        value: {
          homeNodeId: "dev-2",
          previousHomeNodeId: "dev-1",
          alreadyHome: false,
          leaderTransferRequested: true,
          handoverPending: false,
        },
      }),
    );
    const homeRes = await mutateFleetHome(
      { baseUrl: "http://127.0.0.1:8787", token: "tok" },
      "dev-2",
      { confirmSwitch: true },
      okHomeFetch,
    );
    expect(homeRes).toEqual({
      homeNodeId: "dev-2",
      previousHomeNodeId: "dev-1",
      alreadyHome: false,
      leaderTransferRequested: true,
      handoverPending: false,
    });
    expect(okHomeFetch).toHaveBeenCalledWith(
      "http://127.0.0.1:8787/api/fleet/home",
      expect.objectContaining({
        method: "POST",
        body: JSON.stringify({ nodeId: "dev-2", confirmSwitch: true }),
      }),
    );

    const stepFetch = vi.fn<typeof fetch>().mockResolvedValueOnce(
      jsonResponse({
        status: "ok",
        value: {
          homeNodeId: "dev-3",
          previousHomeNodeId: "dev-2",
          alreadyHome: false,
          leaderTransferRequested: false,
          handoverPending: true,
        },
      }),
    );
    const stepRes = await stepDownFleetHome(
      { baseUrl: "http://127.0.0.1:8787", token: "tok" },
      "dev-3",
      stepFetch,
    );
    expect(stepRes.handoverPending).toBe(true);
    expect(stepFetch).toHaveBeenCalledWith(
      "http://127.0.0.1:8787/api/fleet/home/step-down",
      expect.objectContaining({
        method: "POST",
        body: JSON.stringify({ targetNodeId: "dev-3" }),
      }),
    );

    const votersFetch = vi.fn<typeof fetch>().mockResolvedValueOnce(
      jsonResponse({
        status: "ok",
        value: {
          voterNodeIds: ["mac-mini"],
          learnerNodeIds: ["mbp", "aws-dev"],
          previousVoterNodeIds: ["aws-dev", "mac-mini", "mbp"],
          changed: true,
        },
      }),
    );
    const votersRes = await mutateFleetVoters(
      { baseUrl: "http://127.0.0.1:8787", token: "tok" },
      ["mac-mini"],
      { confirmShrink: true },
      votersFetch,
    );
    expect(votersRes).toEqual({
      voterNodeIds: ["mac-mini"],
      learnerNodeIds: ["mbp", "aws-dev"],
      previousVoterNodeIds: ["aws-dev", "mac-mini", "mbp"],
      changed: true,
    });
    expect(votersFetch).toHaveBeenCalledWith(
      "http://127.0.0.1:8787/api/fleet/voters",
      expect.objectContaining({
        method: "POST",
        body: JSON.stringify({ voterNodeIds: ["mac-mini"], confirmShrink: true }),
      }),
    );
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
