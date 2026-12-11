import { describe, expect, it } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import {
  parseFleetUpdateCheckResult,
  parseOpenCodexSyncResult,
  parseSshHostPrepareResult,
  type FleetAppOrServerUpdateItem,
  type FleetRuntimeUpdateItem,
  type FleetUpdateCheckResult,
} from "../host/fleetUpdateRpc.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import {
  countFleetUpdateTabs,
  countFleetUpdateMachines,
  countSelectedActionable,
  formatMachineDisplayName,
  formatVersionDelta,
  isHubUpdatePending,
  isSelectableAppServerItem,
  isSelectableRuntimeItem,
  mergeFleetUpdateCheckSelection,
  orderSelectedTargetsForApply,
  resolveDefaultActiveTab,
  selectableAppServerIds,
  sortAppServerItemsForDisplay,
  sortRuntimeItemsForDisplay,
  type RowProgressMap,
} from "./updateEverything.logic.ts";

const appServer = (
  overrides: Partial<FleetAppOrServerUpdateItem> & Pick<FleetAppOrServerUpdateItem, "id" | "hostId" | "hostName">,
): FleetAppOrServerUpdateItem => ({
  kind: "server",
  status: "update_available",
  currentVersion: "0.24.0",
  targetVersion: "0.25.0",
  needsPrepare: false,
  error: null,
  isHome: false,
  ...overrides,
});

const runtimeItem = (
  overrides: Partial<FleetRuntimeUpdateItem> &
    Pick<FleetRuntimeUpdateItem, "id" | "hostId" | "hostName" | "runtime" | "runtimeLabel">,
): FleetRuntimeUpdateItem => ({
  status: "update_available",
  currentVersion: "1.0.0",
  targetVersion: "1.1.0",
  isHome: false,
  error: null,
  ...overrides,
});

const makeCheck = (
  appAndServers: ReadonlyArray<FleetAppOrServerUpdateItem>,
  runtimes: ReadonlyArray<FleetRuntimeUpdateItem>,
  checkingMore = false,
): FleetUpdateCheckResult => ({
  checkedAt: "2026-12-02T12:00:00.000Z",
  checkingMore,
  appAndServers,
  runtimes,
});

async function openFakeClient(): Promise<{ fake: FakeHost; client: HostClient }> {
  const fake = new FakeHost(demoWorld(), { connect: "open", runStepMs: 5 });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  if (client.getSnapshot().connection !== "open") {
    await new Promise<void>((resolve) => {
      const stop = client.subscribe(() => {
        if (client.getSnapshot().connection === "open") {
          stop();
          resolve();
        }
      });
    });
  }
  return { fake, client };
}

class ScriptedTransport implements Transport {
  state: ConnectionState = "open";
  private readonly frameCbs = new Set<(frame: HostFrame) => void>();
  private readonly stateCbs = new Set<(state: ConnectionState) => void>();
  private readonly onSend: (frame: ClientFrame, emit: (frame: HostFrame) => void) => void;

  constructor(onSend: (frame: ClientFrame, emit: (frame: HostFrame) => void) => void) {
    this.onSend = onSend;
  }

  send(frame: ClientFrame): void {
    this.onSend(frame, (reply) => this.emit(reply));
  }
  emit(reply: HostFrame): void {
    queueMicrotask(() => {
      for (const cb of this.frameCbs) cb(reply);
    });
  }
  onFrame(cb: (frame: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => { this.frameCbs.delete(cb); };
  }
  onState(cb: (state: ConnectionState) => void): () => void {
    this.stateCbs.add(cb);
    return () => { this.stateCbs.delete(cb); };
  }
  close(): void {
    this.state = "closed";
    for (const cb of this.stateCbs) cb("closed");
  }
}

describe("formatMachineDisplayName", () => {
  it("handles plain name, subtitle, deduplication, and empty name fallback", () => {
    expect(formatMachineDisplayName("studio-mac")).toBe("studio-mac");
    expect(formatMachineDisplayName("  MacBook Pro  ", "")).toBe("MacBook Pro");
    expect(formatMachineDisplayName("MacBook Pro", "   ")).toBe("MacBook Pro");
    expect(formatMachineDisplayName("cc-04", "Cursor Cloud")).toBe("cc-04 (Cursor Cloud)");
    expect(formatMachineDisplayName(" cc-07 ", " Cursor Cloud ")).toBe("cc-07 (Cursor Cloud)");
    expect(formatMachineDisplayName("cc-04 (Cursor Cloud)", "Cursor Cloud")).toBe("cc-04 (Cursor Cloud)");
    expect(formatMachineDisplayName("cursor cloud box", "Cursor Cloud")).toBe("cursor cloud box");
    expect(formatMachineDisplayName("", "Cursor Cloud")).toBe("Cursor Cloud");
    expect(formatMachineDisplayName("   ", "Cursor Cloud")).toBe("Cursor Cloud");
    expect(formatMachineDisplayName("   ", "   ")).toBe("");
  });
});

describe("formatVersionDelta", () => {
  it("formats version pairs, partial versions, empty inputs, and never emits em-dash", () => {
    expect(formatVersionDelta("0.42.0", "0.43.1")).toBe("0.42.0 \u2192 0.43.1");
    expect(formatVersionDelta(" 0.24.0 ", " 0.25.0 ")).toBe("0.24.0 \u2192 0.25.0");
    expect(formatVersionDelta(null, "0.43.1")).toBe("\u2192 0.43.1");
    expect(formatVersionDelta(undefined, "0.43.1")).toBe("\u2192 0.43.1");
    expect(formatVersionDelta("0.42.0", null)).toBe("0.42.0");
    expect(formatVersionDelta("0.42.0", "")).toBe("0.42.0");
    expect(formatVersionDelta(null, null)).toBe("");
    expect(formatVersionDelta("", "   ")).toBe("");

    const samples: ReadonlyArray<[string | null | undefined, string | null | undefined]> = [
      ["0.42.0", "0.43.1"], [null, "0.43.1"], ["0.42.0", null], [null, null], ["", ""],
    ];
    for (const [current, target] of samples) {
      expect(formatVersionDelta(current, target)).not.toContain("\u2014");
    }
  });
});

describe("sortAppServerItemsForDisplay", () => {
  it("orders desktop app, Home server, other updatable servers alpha, needs_prepare alpha, then up_to_date", () => {
    const input = [
      appServer({ id: "server:zeta", hostId: "zeta", hostName: "zeta", status: "up_to_date" }),
      appServer({ id: "server:cc-09", hostId: "cc-09", hostName: "cc-09", status: "needs_prepare", needsPrepare: true }),
      appServer({ id: "server:studio-mac", hostId: "studio-mac", hostName: "studio-mac" }),
      appServer({ id: "server:alpha", hostId: "alpha", hostName: "alpha" }),
      appServer({ id: "server:home-box", hostId: "home-box", hostName: "z-home-server", isHome: true }),
      appServer({ id: "server:cc-02", hostId: "cc-02", hostName: "cc-02", status: "update_available", needsPrepare: true }),
      appServer({ id: "app:local", kind: "app", hostId: "local", hostName: "MacBook Pro", isHome: true }),
      appServer({ id: "server:beta", hostId: "beta", hostName: "beta", status: "up_to_date" }),
    ];

    const sorted = sortAppServerItemsForDisplay(input);

    expect(sorted.map((item) => item.id)).toEqual([
      "app:local",
      "server:home-box",
      "server:alpha",
      "server:studio-mac",
      "server:cc-02",
      "server:cc-09",
      "server:beta",
      "server:zeta",
    ]);
    expect(input[0]?.id).toBe("server:zeta");
  });
});

describe("sortRuntimeItemsForDisplay", () => {
  it("places OpenCodex Home before Children, then provider CLIs by machine display name and runtime label", () => {
    const input = [
      runtimeItem({ id: "rt:studio:pi", hostId: "studio-mac", hostName: "studio-mac", runtime: "pi", runtimeLabel: "Pi" }),
      runtimeItem({ id: "rt:cc-04:opencodex", hostId: "cc-04", hostName: "cc-04", hostSubtitle: "Cursor Cloud", runtime: "opencodex", runtimeLabel: "OpenCodex" }),
      runtimeItem({ id: "rt:cc-04:cursor", hostId: "cc-04", hostName: "cc-04", hostSubtitle: "Cursor Cloud", runtime: "cursor", runtimeLabel: "Cursor" }),
      runtimeItem({ id: "rt:studio:antigravity", hostId: "studio-mac", hostName: "studio-mac", runtime: "antigravity", runtimeLabel: "Antigravity" }),
      runtimeItem({ id: "rt:local:opencode", hostId: "local", hostName: "MacBook Pro", runtime: "opencode", runtimeLabel: "OpenCode", isHome: true }),
      runtimeItem({ id: "rt:cc-04:codex", hostId: "cc-04", hostName: "cc-04", hostSubtitle: "Cursor Cloud", runtime: "codex", runtimeLabel: "Codex" }),
      runtimeItem({ id: "rt:local:claude", hostId: "local", hostName: "MacBook Pro", runtime: "claude", runtimeLabel: "Claude", isHome: true }),
      runtimeItem({ id: "rt:cc-01:opencodex", hostId: "cc-01", hostName: "cc-01", hostSubtitle: "Cursor Cloud", runtime: "opencodex", runtimeLabel: "OpenCodex" }),
      runtimeItem({ id: "rt:local:opencodex", hostId: "local", hostName: "MacBook Pro", runtime: "opencodex", runtimeLabel: "OpenCodex", isHome: true }),
    ];

    expect(sortRuntimeItemsForDisplay(input).map((item) => item.id)).toEqual([
      "rt:local:opencodex",
      "rt:cc-01:opencodex",
      "rt:cc-04:opencodex",
      "rt:cc-04:codex",
      "rt:cc-04:cursor",
      "rt:local:claude",
      "rt:local:opencode",
      "rt:studio:antigravity",
      "rt:studio:pi",
    ]);
  });
});

describe("orderSelectedTargetsForApply", () => {
  it("enforces deterministic Home-before-Children ordering and ignores needs_prepare, up_to_date, and succeeded items", () => {
    const check = makeCheck(
      [
        appServer({ id: "server:cc-07", hostId: "cc-07", hostName: "cc-07", status: "needs_prepare", needsPrepare: true }),
        appServer({ id: "server:up-to-date", hostId: "mini", hostName: "mini", status: "up_to_date" }),
        appServer({ id: "server:done", hostId: "done", hostName: "done" }),
        appServer({ id: "server:studio-mac", hostId: "studio-mac", hostName: "studio-mac" }),
        appServer({ id: "app:local", kind: "app", hostId: "local", hostName: "MacBook Pro", isHome: true }),
      ],
      [
        runtimeItem({ id: "rt:cc-04:opencodex", hostId: "cc-04", hostName: "cc-04", runtime: "opencodex", runtimeLabel: "OpenCodex", targetVersion: "0.12.0" }),
        runtimeItem({ id: "rt:local:opencodex", hostId: "local", hostName: "MacBook Pro", runtime: "opencodex", runtimeLabel: "OpenCodex", isHome: true, targetVersion: "0.12.0" }),
        runtimeItem({ id: "rt:cc-04:codex", hostId: "cc-04", hostName: "cc-04", runtime: "codex", runtimeLabel: "Codex", targetVersion: "0.43.1" }),
        runtimeItem({ id: "rt:local:claude-current", hostId: "local", hostName: "MacBook Pro", runtime: "claude", runtimeLabel: "Claude", status: "up_to_date" }),
        runtimeItem({ id: "rt:local:pi-done", hostId: "local", hostName: "MacBook Pro", runtime: "pi", runtimeLabel: "Pi" }),
      ],
    );

    const selected = new Set([
      "rt:cc-04:opencodex",
      "rt:local:opencodex",
      "rt:cc-04:codex",
      "rt:local:claude-current",
      "rt:local:pi-done",
      "server:cc-07",
      "server:up-to-date",
      "server:done",
      "server:studio-mac",
      "app:local",
    ]);
    const progress: RowProgressMap = {
      "server:done": { status: "succeeded" },
      "rt:local:pi-done": { status: "succeeded" },
    };

    const result = orderSelectedTargetsForApply(check, selected, progress);

    expect(result.itemIds).toEqual([
      "app:local",
      "server:studio-mac",
      "rt:local:opencodex",
      "rt:cc-04:opencodex",
      "rt:cc-04:codex",
    ]);
    expect(result.targets).toEqual([
      { id: "app:local", category: "app_and_servers", kind: "app", hostId: "local", targetVersion: "0.25.0" },
      { id: "server:studio-mac", category: "app_and_servers", kind: "server", hostId: "studio-mac", targetVersion: "0.25.0" },
      { id: "rt:local:opencodex", category: "runtimes", kind: "runtime", hostId: "local", runtime: "opencodex", targetVersion: "0.12.0" },
      { id: "rt:cc-04:opencodex", category: "runtimes", kind: "runtime", hostId: "cc-04", runtime: "opencodex", targetVersion: "0.12.0" },
      { id: "rt:cc-04:codex", category: "runtimes", kind: "runtime", hostId: "cc-04", runtime: "codex", targetVersion: "0.43.1" },
    ]);
  });
});

describe("mergeFleetUpdateCheckSelection", () => {
  it("selects newly discovered actionable items, preserves deselections across streams, and drops disappeared or succeeded items", () => {
    const initialCheck = makeCheck(
      [
        appServer({ id: "app:local", kind: "app", hostId: "local", hostName: "MacBook Pro" }),
        appServer({ id: "server:studio-mac", hostId: "studio-mac", hostName: "studio-mac" }),
        appServer({ id: "server:cc-07", hostId: "cc-07", hostName: "cc-07", status: "needs_prepare", needsPrepare: true }),
      ],
      [runtimeItem({ id: "rt:local:claude", hostId: "local", hostName: "MacBook Pro", runtime: "claude", runtimeLabel: "Claude" })],
      true,
    );

    const firstSelected = mergeFleetUpdateCheckSelection(null, initialCheck, new Set(), {});
    expect([...firstSelected].sort()).toEqual(["app:local", "rt:local:claude", "server:studio-mac"]);

    const userAdjusted = new Set(firstSelected);
    userAdjusted.delete("server:studio-mac");

    const nextCheck = makeCheck(
      [
        appServer({ id: "app:local", kind: "app", hostId: "local", hostName: "MacBook Pro" }),
        appServer({ id: "server:studio-mac", hostId: "studio-mac", hostName: "studio-mac" }),
        appServer({ id: "server:cc-07", hostId: "cc-07", hostName: "cc-07", status: "update_available", needsPrepare: false }),
      ],
      [runtimeItem({ id: "rt:cc-04:codex", hostId: "cc-04", hostName: "cc-04", runtime: "codex", runtimeLabel: "Codex" })],
      false,
    );

    const merged = mergeFleetUpdateCheckSelection(initialCheck, nextCheck, userAdjusted, {
      "app:local": { status: "succeeded" },
    });
    expect([...merged].sort()).toEqual(["rt:cc-04:codex", "server:cc-07"]);
  });
});

describe("tab counts, actionable counts, and default active tab", () => {
  it("counts distinct actionable machines without changing tab row counts", () => {
    const app = appServer({ id: "app:local", kind: "app", hostId: "local", hostName: "Local" });
    const runtime = runtimeItem({ id: "runtime:local", hostId: "local", hostName: "Local", runtime: "codex", runtimeLabel: "Codex" });
    const check = makeCheck([app], [runtime]);
    expect(countFleetUpdateMachines(check, {})).toBe(1);
    expect(countFleetUpdateTabs(check, {})).toEqual({ appAndServers: 1, runtimes: 1, total: 2 });
    expect(countFleetUpdateMachines(check, { "app:local": { status: "succeeded" } })).toBe(1);
  });

  it("counts positive partial results and counts a late duplicate only once", () => {
    const app = appServer({ id: "app:local", kind: "app", hostId: "local", hostName: "Local" });
    const runtime = runtimeItem({ id: "runtime:local", hostId: "local", hostName: "Local", runtime: "codex", runtimeLabel: "Codex" });
    expect(countFleetUpdateMachines(makeCheck([], [], true), {})).toBeNull();
    expect(countFleetUpdateMachines(makeCheck([app], [], true), {})).toBe(1);
    expect(countFleetUpdateMachines(makeCheck([app], [runtime], true), {})).toBe(1);
    expect(countFleetUpdateMachines(makeCheck([app], [runtime]), {})).toBe(1);
    expect(countFleetUpdateMachines({ ...makeCheck([app], [runtime]), timedOutHosts: ["remote"] }, {})).toBe(1);
    expect(countFleetUpdateMachines({ ...makeCheck([app], [runtime]), errors: [{ host: "remote", error: "unreachable" }] }, {})).toBe(1);
  });

  it("computes counts and resolves default active tab across progress states", () => {
    expect(countFleetUpdateTabs(null, {})).toEqual({ appAndServers: 0, runtimes: 0, total: 0 });
    expect(countSelectedActionable(null, new Set(["app:local"]), {})).toBe(0);
    expect(resolveDefaultActiveTab(null, {})).toBe("app_and_servers");

    const check = makeCheck(
      [
        appServer({ id: "app:local", kind: "app", hostId: "local", hostName: "MacBook Pro" }),
        appServer({ id: "server:cc-07", hostId: "cc-07", hostName: "cc-07", status: "needs_prepare", needsPrepare: true }),
        appServer({ id: "server:done", hostId: "done", hostName: "done", status: "up_to_date" }),
      ],
      [
        runtimeItem({ id: "rt:local:opencodex", hostId: "local", hostName: "MacBook Pro", runtime: "opencodex", runtimeLabel: "OpenCodex", isHome: true }),
        runtimeItem({ id: "rt:local:claude", hostId: "local", hostName: "MacBook Pro", runtime: "claude", runtimeLabel: "Claude", status: "up_to_date" }),
      ],
    );

    expect(countFleetUpdateTabs(check, {})).toEqual({ appAndServers: 2, runtimes: 1, total: 3 });
    expect(resolveDefaultActiveTab(check, {})).toBe("app_and_servers");

    const selected = new Set(["app:local", "server:cc-07", "server:done", "rt:local:opencodex", "rt:local:claude", "unknown:id"]);
    expect(countSelectedActionable(check, selected, {})).toBe(2);

    const afterApps: RowProgressMap = {
      "app:local": { status: "succeeded" },
      "server:cc-07": { status: "succeeded" },
    };
    expect(countFleetUpdateTabs(check, afterApps)).toEqual({ appAndServers: 0, runtimes: 1, total: 1 });
    expect(countSelectedActionable(check, selected, afterApps)).toBe(1);
    expect(resolveDefaultActiveTab(check, afterApps)).toBe("runtimes");

    const allSucceeded: RowProgressMap = { ...afterApps, "rt:local:opencodex": { status: "succeeded" } };
    expect(countFleetUpdateTabs(check, allSucceeded)).toEqual({ appAndServers: 0, runtimes: 0, total: 0 });
    expect(resolveDefaultActiveTab(check, allSucceeded)).toBe("app_and_servers");
  });

  it("excludes error runtimes and skipped or unknown_outcome progress states from selection, counts, and apply targets", () => {
    const errRuntime = runtimeItem({ id: "rt:cc-04:broken", hostId: "cc-04", hostName: "cc-04", runtime: "codex", runtimeLabel: "Codex", status: "error", error: "auth_failed" });
    const okRuntime = runtimeItem({ id: "rt:cc-04:codex", hostId: "cc-04", hostName: "cc-04", runtime: "codex", runtimeLabel: "Codex" });
    const skippedRuntime = runtimeItem({ id: "rt:local:claude", hostId: "local", hostName: "MacBook Pro", runtime: "claude", runtimeLabel: "Claude" });
    const unknownRuntime = runtimeItem({ id: "rt:studio:pi", hostId: "studio-mac", hostName: "studio-mac", runtime: "pi", runtimeLabel: "Pi" });
    const skippedServer = appServer({ id: "server:skip", hostId: "skip", hostName: "skip" });
    const unknownServer = appServer({ id: "server:unk", hostId: "unk", hostName: "unk" });
    const okServer = appServer({ id: "server:ok", hostId: "ok", hostName: "ok" });

    expect(isSelectableRuntimeItem(errRuntime)).toBe(false);
    expect(isSelectableRuntimeItem(okRuntime, { status: "skipped" })).toBe(false);
    expect(isSelectableRuntimeItem(okRuntime, { status: "unknown_outcome" })).toBe(false);
    expect(isSelectableRuntimeItem(okRuntime, { status: "failed" })).toBe(true);
    expect(isSelectableAppServerItem(okServer, { status: "skipped" })).toBe(false);
    expect(isSelectableAppServerItem(okServer, { status: "unknown_outcome" })).toBe(false);

    const check = makeCheck([skippedServer, unknownServer, okServer], [errRuntime, okRuntime, skippedRuntime, unknownRuntime]);
    const progress: RowProgressMap = {
      "server:skip": { status: "skipped" },
      "server:unk": { status: "unknown_outcome" },
      "rt:local:claude": { status: "skipped" },
      "rt:studio:pi": { status: "unknown_outcome" },
    };

    expect(countFleetUpdateTabs(check, progress)).toEqual({ appAndServers: 2, runtimes: 2, total: 4 });
    expect(countFleetUpdateTabs(makeCheck([], [errRuntime, okRuntime]), {})).toEqual({ appAndServers: 0, runtimes: 1, total: 1 });

    const allIds = new Set(["server:skip", "server:unk", "server:ok", "rt:cc-04:broken", "rt:cc-04:codex", "rt:local:claude", "rt:studio:pi"]);
    expect(countSelectedActionable(check, allIds, progress)).toBe(2);
    expect(orderSelectedTargetsForApply(check, allIds, progress).itemIds).toEqual(["server:ok", "rt:cc-04:codex"]);
    expect([...mergeFleetUpdateCheckSelection(null, check, new Set(), progress)].sort()).toEqual(["rt:cc-04:codex", "server:ok"]);
  });
});

describe("HostClient + FakeHost fleet update integration", () => {
  it("checks, applies with Home-before-Children ordering, syncs OpenCodex, and prepares cc-07", async () => {
    const { client } = await openFakeClient();

    const initial = await client.fleetUpdateCheck();
    expect(initial.ok).toBe(true);
    if (!initial.ok) return;

    expect(initial.value.appAndServers.map((item) => [item.id, item.status])).toEqual([
      ["app:local", "update_available"],
      ["server:studio-mac", "update_available"],
      ["server:cc-07", "needs_prepare"],
    ]);
    expect(initial.value.runtimes.map((item) => [item.id, item.runtime, item.isHome])).toEqual([
      ["runtime:local:opencodex", "opencodex", true],
      ["runtime:cc-04:opencodex", "opencodex", false],
      ["runtime:cc-04:codex", "codex", false],
      ["runtime:local:claude", "claude", true],
      ["runtime:studio-mac:antigravity", "antigravity", false],
    ]);

    const applied = await client.fleetUpdateApply({
      runtimeIds: [
        "runtime:cc-04:opencodex",
        "runtime:local:opencodex",
        "runtime:cc-04:codex",
      ],
      serverIds: [
        "server:studio-mac",
        "server:cc-07",
      ],
    });
    expect(applied.ok).toBe(true);
    if (!applied.ok) return;

    expect(applied.value.openCodexOrderEnforced).toBe(true);
    const resultIds = applied.value.results.map((entry) => entry.id);
    expect(resultIds.indexOf("runtime:local:opencodex")).toBeLessThan(resultIds.indexOf("runtime:cc-04:opencodex"));
    expect(applied.value.results.find((entry) => entry.id === "server:studio-mac")).toMatchObject({
      ok: true,
      status: "succeeded",
      previousVersion: "0.24.0",
      updatedVersion: "0.25.0",
    });
    expect(applied.value.results.find((entry) => entry.id === "server:cc-07")).toMatchObject({
      ok: false,
      status: "skipped",
    });

    const afterApply = await client.fleetUpdateCheck();
    expect(afterApply.ok).toBe(true);
    if (!afterApply.ok) return;

    expect(afterApply.value.appAndServers.find((i) => i.id === "server:studio-mac")).toMatchObject({ status: "up_to_date", currentVersion: "0.25.0" });
    expect(afterApply.value.runtimes.find((i) => i.id === "runtime:local:opencodex")).toMatchObject({ status: "up_to_date", currentVersion: "0.12.0" });
    expect(afterApply.value.runtimes.find((i) => i.id === "runtime:cc-04:opencodex")).toMatchObject({ status: "up_to_date", currentVersion: "0.12.0" });
    expect(afterApply.value.runtimes.find((i) => i.id === "runtime:cc-04:codex")).toMatchObject({ status: "up_to_date", currentVersion: "0.43.1" });

    const synced = await client.openCodexSync();
    expect(synced.ok).toBe(true);
    if (!synced.ok) return;

    expect(synced.value.homeHost).toBe("MacBook Pro");
    expect(synced.value.syncedHosts).toContain("cc-04");
    expect(synced.value.failedHosts).toEqual([]);
    expect(synced.value.modelsLoaded).toBeGreaterThan(0);

    const prepared = await client.sshHostPrepare({ host: "cc-07", hostId: "cc-07" });
    expect(prepared.ok).toBe(true);
    if (!prepared.ok) return;

    expect(prepared.value).toMatchObject({ host: "cc-07", status: "ready", serverHealthy: true, error: null });
    expect(prepared.value.providersDiagnosed.length).toBeGreaterThan(0);

    const afterPrepare = await client.fleetUpdateCheck();
    expect(afterPrepare.ok).toBe(true);
    if (!afterPrepare.ok) return;

    expect(afterPrepare.value.appAndServers.find((i) => i.id === "server:cc-07")).toMatchObject({
      status: "up_to_date",
      needsPrepare: false,
      currentVersion: "0.25.0",
    });

    client.close();
  });

  it("reports parse_error (unsupported: false) when a fleet update command_result value is malformed", async () => {
    const transport = new ScriptedTransport((frame, emit) => {
      const raw = frame as unknown as Record<string, unknown>;
      if (typeof raw["reqId"] !== "string") return;
      if (
        raw["type"] === "fleet_update_check" ||
        raw["type"] === "fleet_update_apply" ||
        raw["type"] === "opencodex_sync" ||
        raw["type"] === "ssh_host_prepare"
      ) {
        emit({ type: "command_result", reqId: raw["reqId"], ok: true, value: { unexpected: true } as unknown as import("@goat2/contracts-rs").CommandValue });
      }
    });

    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    client.commandTimeoutMs = 5_000;

    const answers = await Promise.all([
      client.fleetUpdateCheck(),
      client.fleetUpdateApply({ serverIds: ["app:local"], runtimeIds: [] }),
      client.openCodexSync(),
      client.sshHostPrepare({ host: "cc-07" }),
    ]);

    for (const answer of answers) {
      expect(answer).toMatchObject({
        ok: false,
        unsupported: false,
        error: { code: "internal", reason: "parse_error", retryable: false },
      });
    }
    client.close();
  });

  it("matches unscoped bad_frame by command name without stealing concurrent fleetUpdateCheck or listComputerUseTargets", async () => {
    const startPair = () => {
      const reqIds: { apps: string | null; check: string | null } = { apps: null, check: null };
      const transport = new ScriptedTransport((frame) => {
        const raw = frame as unknown as Record<string, unknown>;
        if (raw["type"] === "list_desktop_apps" && typeof raw["reqId"] === "string") reqIds.apps = raw["reqId"];
        if (raw["type"] === "fleet_update_check" && typeof raw["reqId"] === "string") reqIds.check = raw["reqId"];
      });
      const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
      client.commandTimeoutMs = 5_000;
      const targetsPromise = client.listComputerUseTargets();
      const checkPromise = client.fleetUpdateCheck();
      return { client, transport, reqIds, targetsPromise, checkPromise };
    };

    const a = startPair();
    let checkSettled = false;
    void a.checkPromise.then(() => { checkSettled = true; });
    a.transport.emit({ type: "error", code: "bad_frame", message: "unknown variant `list_desktop_apps`" });
    expect(await a.targetsPromise).toMatchObject({ ok: false, unsupported: true });
    await Promise.resolve();
    expect(checkSettled).toBe(false);
    expect(a.reqIds.check).not.toBeNull();
    a.transport.emit({
      type: "command_result",
      reqId: a.reqIds.check ?? "",
      ok: true,
      value: { checkedAt: "2026-12-02T12:00:00.000Z", checkingMore: false, appAndServers: [], runtimes: [] } as unknown as import("@goat2/contracts-rs").CommandValue,
    });
    expect((await a.checkPromise).ok).toBe(true);
    a.client.close();

    const b = startPair();
    let targetsSettled = false;
    void b.targetsPromise.then(() => { targetsSettled = true; });
    b.transport.emit({ type: "error", code: "bad_frame", message: "unknown variant `fleet_update_check`" });
    expect(await b.checkPromise).toMatchObject({ ok: false, unsupported: true });
    await Promise.resolve();
    expect(targetsSettled).toBe(false);
    expect(b.reqIds.apps).not.toBeNull();
    b.transport.emit({
      type: "command_result",
      reqId: b.reqIds.apps ?? "",
      ok: true,
      value: { desktopApps: { computerUseEnabled: true, apps: [{ id: "com.apple.Safari", name: "Safari", bundleId: "com.apple.Safari", running: true } as unknown as import("@goat2/contracts-rs").DesktopAppEntry] } } as unknown as import("@goat2/contracts-rs").CommandValue,
    });
    expect((await b.targetsPromise).ok).toBe(true);
    b.client.close();
  });
});

describe("defensive fleet update RPC parsers", () => {
  it("fails closed on unknown app/server and runtime statuses in parseFleetUpdateCheckResult", () => {
    const parsed = parseFleetUpdateCheckResult({
      checkedAt: "2026-12-02T12:00:00.000Z",
      checkingMore: false,
      appAndServers: [
        { id: "server:auth", hostId: "cc-01", hostName: "cc-01", status: "auth_failed" },
        { id: "server:missing", hostId: "cc-02", hostName: "cc-02" },
        { id: "server:ok", hostId: "cc-03", hostName: "cc-03", status: "update_available" },
      ],
      runtimes: [
        { id: "rt:auth", hostId: "cc-01", hostName: "cc-01", runtime: "codex", status: "auth_failed" },
        { id: "rt:ok", hostId: "cc-03", hostName: "cc-03", runtime: "claude", status: "up_to_date" },
      ],
    });

    expect(parsed).not.toBeNull();
    expect(parsed?.appAndServers.map((item) => [item.id, item.status])).toEqual([
      ["server:auth", "error"],
      ["server:missing", "error"],
      ["server:ok", "update_available"],
    ]);
    expect(parsed?.runtimes.map((item) => [item.id, item.status])).toEqual([
      ["rt:auth", "error"],
      ["rt:ok", "up_to_date"],
    ]);
    expect(parseFleetUpdateCheckResult({})).toBeNull();
  });

  it("parses OpenCodexSyncResult with both string and object failedHosts without fabricating error copy", () => {
    expect(
      parseOpenCodexSyncResult({
        openCodexSync: {
          homeHost: "MacBook Pro",
          syncedHosts: ["cc-04", " ", "studio-mac"],
          failedHosts: [
            "cc-08",
            { host: "cc-09", error: "SSH handshake timed out" },
            { hostId: "cc-10", message: "Auth rejected" },
            "",
            { host: "" },
          ],
          modelsLoaded: 12,
        },
      }),
    ).toEqual({
      homeHost: "MacBook Pro",
      syncedHosts: ["cc-04", "studio-mac"],
      failedHosts: [
        { host: "cc-08", error: "" },
        { host: "cc-09", error: "SSH handshake timed out" },
        { host: "cc-10", error: "Auth rejected" },
      ],
      deferredHosts: [],
      unknownHosts: [],
      modelsLoaded: 12,
    });
    // P1-03.1: Children not synced this time are kept with their reason; malformed rows are dropped.
    expect(
      parseOpenCodexSyncResult({
        homeHost: "home",
        syncedHosts: ["home"],
        failedHosts: [{ host: "linked-elsewhere", error: "not on this Home's link", linkMismatch: "other_link" }],
        deferredHosts: [
          { host: "busy-child", reason: "busy", busyThreads: 2 },
          { host: "ssh-only", reason: "not_fenced" },
          { host: "", reason: "busy" },
          { host: "x" },
        ],
        unknownHosts: [{ host: "slow-child", cause: "timed_out" }, { host: "y" }],
        modelsLoaded: 3,
      }),
    ).toEqual({
      homeHost: "home",
      syncedHosts: ["home"],
      failedHosts: [{ host: "linked-elsewhere", error: "not on this Home's link", linkMismatch: "other_link" }],
      deferredHosts: [
        { host: "busy-child", reason: "busy", busyThreads: 2 },
        { host: "ssh-only", reason: "not_fenced" },
      ],
      unknownHosts: [{ host: "slow-child", cause: "timed_out" }],
      modelsLoaded: 3,
    });
    expect(parseOpenCodexSyncResult(null)).toBeNull();
    expect(parseOpenCodexSyncResult({})).toBeNull();
  });

  it("fails closed on unknown SshHostPrepareResult statuses and only accepts string arrays for providersDiagnosed", () => {
    expect(
      parseSshHostPrepareResult({
        host: "cc-07", status: "ready", stage: "verified", version: "0.25.0",
        serverHealthy: true, providersDiagnosed: ["codex", "  ", "claude"], error: null,
      }),
    ).toEqual({
      host: "cc-07", status: "ready", stage: "verified", version: "0.25.0",
      serverHealthy: true, providersDiagnosed: ["codex", "claude"], error: null,
    });

    expect(
      parseSshHostPrepareResult({
        sshHostPrepare: { hostId: "cc-08", status: "prepared", providersDiagnosed: 3 },
      }),
    ).toEqual({
      host: "cc-08", status: "prepared", stage: "prepared", version: null,
      serverHealthy: true, providersDiagnosed: [], error: null,
    });

    expect(
      parseSshHostPrepareResult({
        result: { host: "cc-09", serverHealthy: true, providersDiagnosed: true },
      }),
    ).toEqual({
      host: "cc-09", status: "ready", stage: "ready", version: null,
      serverHealthy: true, providersDiagnosed: [], error: null,
    });

    expect(
      parseSshHostPrepareResult({
        host: "cc-10", status: "auth_failed", serverHealthy: true, providersDiagnosed: false,
      }),
    ).toEqual({
      host: "cc-10", status: "failed", stage: "auth_failed", version: null,
      serverHealthy: false, providersDiagnosed: [], error: "auth_failed",
    });

    expect(
      parseSshHostPrepareResult({
        host: "cc-12", status: "trust_pending",
      }),
    ).toEqual({
      host: "cc-12", status: "failed", stage: "trust_pending", version: null,
      serverHealthy: false, providersDiagnosed: [], error: "trust_pending",
    });

    expect(parseSshHostPrepareResult({ host: "cc-11" })).toBeNull();
    expect(parseSshHostPrepareResult(null)).toBeNull();
  });
});

describe("rows whose latest version is unknown", () => {
  it("counts and selects only rows with a known newer version, in host and legacy row shapes", () => {
    const parsed = parseFleetUpdateCheckResult({
      checkedAt: "2026-12-03T12:00:00.000Z",
      checkingMore: false,
      appAndServers: [],
      runtimes: [
        { id: "dev-studio:claude", host: "pen-macstudio", machineLabel: "macstudio", runtime: "claude", kind: "provider_cli",
          openCodexRole: null, currentVersion: "2.1.0", updateAvailable: false, selectable: false, reason: "latest_version_unknown" },
        { id: "dev-studio:codex", host: "pen-macstudio", machineLabel: "macstudio", runtime: "codex", kind: "provider_cli",
          openCodexRole: null, currentVersion: "0.42.0", availableVersion: "0.43.1", updateAvailable: true, selectable: true },
        { id: "rt:cc-01:pi", hostId: "cc-01", hostName: "cc-01", runtime: "pi", currentVersion: "0.5.0" },
      ],
    });
    if (!parsed) throw new Error("expected a parsed check");
    const allIds = new Set(parsed.runtimes.map((item) => item.id));

    expect(countFleetUpdateTabs(parsed, {})).toEqual({ appAndServers: 0, runtimes: 1, total: 1 });
    expect(countFleetUpdateMachines(parsed, {})).toBe(1);
    expect([...mergeFleetUpdateCheckSelection(null, parsed, new Set(), {})]).toEqual(["dev-studio:codex"]);
    expect(countSelectedActionable(parsed, allIds, {})).toBe(1);
    expect(orderSelectedTargetsForApply(parsed, allIds).runtimeIds).toEqual(["dev-studio:codex"]);
  });
});

describe("tab-scoped apply and Hub-first pure helpers", () => {
  it("isolates serverIds and runtimeIds strictly by active tab", () => {
    const check = makeCheck(
      [
        appServer({ id: "local:server", hostId: "local", hostName: "mbp-hub", isHome: true, status: "up_to_date" }),
        appServer({ id: "server:cc-01", hostId: "cc-01", hostName: "cc-01" }),
      ],
      [runtimeItem({ id: "rt:cc-01:codex", hostId: "cc-01", hostName: "cc-01", runtime: "codex", runtimeLabel: "Codex" })],
    );
    const both = new Set(["server:cc-01", "rt:cc-01:codex"]);

    expect(countSelectedActionable(check, both, {}, { tab: "app_and_servers" })).toBe(1);
    expect(orderSelectedTargetsForApply(check, both, {}, { tab: "app_and_servers" })).toMatchObject({
      serverIds: ["server:cc-01"],
      runtimeIds: [],
    });

    expect(countSelectedActionable(check, both, {}, { tab: "runtimes" })).toBe(1);
    expect(orderSelectedTargetsForApply(check, both, {}, { tab: "runtimes" })).toMatchObject({
      serverIds: [],
      runtimeIds: ["rt:cc-01:codex"],
    });
  });

  it("blocks Child servers while Hub server or Desktop app update is pending or failed, and unlocks once succeeded", () => {
    const hub = appServer({ id: "local:server", hostId: "local", hostName: "mbp-hub", isHome: true });
    const child = appServer({ id: "server:cc-01", hostId: "cc-01", hostName: "cc-01", isHome: false });
    const check = makeCheck([hub, child], []);
    const both = new Set(["local:server", "server:cc-01"]);

    expect(isHubUpdatePending(check, {}, false)).toBe(true);
    expect(selectableAppServerIds(check.appAndServers, {}, { hubNeedsUpdate: true })).toEqual(["local:server"]);
    expect(orderSelectedTargetsForApply(check, both, {}, { tab: "app_and_servers", hubNeedsUpdate: true })).toMatchObject({
      serverIds: ["local:server"],
      runtimeIds: [],
    });

    // Hub failed -> still pending, Child still blocked
    const hubFailed: RowProgressMap = { "local:server": { status: "failed", error: "timeout" } };
    expect(isHubUpdatePending(check, hubFailed, false)).toBe(true);
    expect(orderSelectedTargetsForApply(check, new Set(["server:cc-01"]), hubFailed, { tab: "app_and_servers", hubNeedsUpdate: true }).serverIds).toEqual([]);

    // Hub succeeded -> pending clears, Child unlocks
    const hubDone: RowProgressMap = { "local:server": { status: "succeeded", version: "0.25.0" } };
    expect(isHubUpdatePending(check, hubDone, false)).toBe(false);
    expect(selectableAppServerIds(check.appAndServers, hubDone, { hubNeedsUpdate: false })).toEqual(["server:cc-01"]);

    // Desktop app update pending -> blocks Child even when Hub server succeeded
    expect(isHubUpdatePending(check, hubDone, true)).toBe(true);
    expect(selectableAppServerIds(check.appAndServers, hubDone, { hubNeedsUpdate: true })).toEqual([]);
  });
});
