import { describe, expect, it } from "vitest";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost } from "../../../../host/fakeHost.ts";
import {
  parseOpenCodexSyncResult,
  parseSshHostPrepareResult,
  type FleetAppOrServerUpdateItem,
  type FleetRuntimeUpdateItem,
  type FleetUpdateCheckResult,
} from "../../../../host/fleetUpdateRpc.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../../../host/wire.ts";
import {
  countFleetUpdateTabs,
  countSelectedActionable,
  formatMachineDisplayName,
  formatVersionDelta,
  mergeFleetUpdateCheckSelection,
  orderSelectedTargetsForApply,
  resolveDefaultActiveTab,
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
    this.onSend(frame, (reply) => {
      queueMicrotask(() => {
        for (const cb of this.frameCbs) cb(reply);
      });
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
      itemIds: [
        "runtime:cc-04:opencodex",
        "runtime:local:opencodex",
        "runtime:cc-04:codex",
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

  it("isolates unscoped bad_frame so fleetUpdateCheck settles immediately as unsupported without failing concurrent reads", async () => {
    let appsReqId: string | null = null;
    const transport = new ScriptedTransport((frame, emit) => {
      const raw = frame as unknown as Record<string, unknown>;
      if (raw["type"] === "list_desktop_apps" && typeof raw["reqId"] === "string") {
        appsReqId = raw["reqId"];
        return;
      }
      if (raw["type"] === "fleet_update_check") {
        emit({ type: "error", code: "bad_frame", message: "unknown variant `fleet_update_check`" });
        if (appsReqId !== null) {
          emit({
            type: "command_result",
            reqId: appsReqId,
            ok: true,
            value: { desktopApps: { apps: [{ id: "com.apple.Safari", name: "Safari", bundleId: "com.apple.Safari" }] } },
          });
        }
      }
    });

    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    client.commandTimeoutMs = 5_000;

    const appsPromise = client.listDesktopApps();
    const checkPromise = client.fleetUpdateCheck();

    const startedAt = Date.now();
    const [checkAnswer, appsAnswer] = await Promise.all([checkPromise, appsPromise]);

    expect(Date.now() - startedAt).toBeLessThan(1_000);
    expect(checkAnswer).toMatchObject({ ok: false, unsupported: true });
    expect(appsAnswer.ok).toBe(true);
    client.close();
  });
});

describe("defensive fleet update RPC parsers", () => {
  it("parses OpenCodexSyncResult with both string and object failedHosts", () => {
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
        { host: "cc-08", error: "Sync failed" },
        { host: "cc-09", error: "SSH handshake timed out" },
        { host: "cc-10", error: "Auth rejected" },
      ],
      modelsLoaded: 12,
    });
    expect(parseOpenCodexSyncResult(null)).toBeNull();
    expect(parseOpenCodexSyncResult({})).toBeNull();
  });

  it("parses SshHostPrepareResult with array, number, and boolean providersDiagnosed", () => {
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
      serverHealthy: true, providersDiagnosed: ["provider-1", "provider-2", "provider-3"], error: null,
    });

    expect(
      parseSshHostPrepareResult({
        result: { host: "cc-09", serverHealthy: true, providersDiagnosed: true },
      }),
    ).toEqual({
      host: "cc-09", status: "ready", stage: "ready", version: null,
      serverHealthy: true, providersDiagnosed: ["diagnosed"], error: null,
    });

    expect(
      parseSshHostPrepareResult({
        host: "cc-10", status: "failed", providersDiagnosed: false, error: "Permission denied",
      }),
    ).toEqual({
      host: "cc-10", status: "failed", stage: "failed", version: null,
      serverHealthy: false, providersDiagnosed: [], error: "Permission denied",
    });

    expect(parseSshHostPrepareResult({ host: "cc-11" })).toBeNull();
    expect(parseSshHostPrepareResult(null)).toBeNull();
  });
});
