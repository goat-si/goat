import { describe, expect, it } from "vitest";
import {
  parseFleetUpdateApplyResult,
  parseFleetUpdateCheckResult,
  parseOpenCodexSyncResult,
  parseSshHostPrepareResult,
} from "./fleetUpdateRpc.ts";

describe("parseFleetUpdateCheckResult", () => {
  it("reads the host's updateAvailable rows, errors and automatic-update states", () => {
    const parsed = parseFleetUpdateCheckResult({
      fleetUpdateCheck: {
        checkedAt: "2026-12-09T00:00:00Z",
        checkingMore: true,
        appAndServers: [
          { id: "mac-b:server", host: "mac-b", machineLabel: "Mac B", kind: "server", updateAvailable: true, availableVersion: "0.30.0" },
          { id: "local:desktop", host: "local", kind: "desktop_app", updateAvailable: false, reason: "up_to_date" },
          { host: "no-id" },
        ],
        runtimes: [
          { id: "mac-b:opencodex", host: "mac-b", runtime: "opencodex", updateAvailable: true, openCodexRole: "child" },
          { id: "mac-b:codex", host: "mac-b", runtime: "codex", updateAvailable: true, selectable: false, reason: "busy" },
        ],
        timedOutHosts: ["mac-c", 3],
        errors: [{ host: "mac-d", error: "offline", reason: "unreachable" }, { host: 1 }],
        autoUpdate: [
          { host: "local", state: { runtimes: true, servers: false, outcome: "waiting", nextAttemptAt: "soon" } },
          { host: "bad", state: { outcome: "exploded" } },
        ],
      },
    });
    expect(parsed).not.toBeNull();
    expect(parsed?.checkingMore).toBe(true);
    expect(parsed?.appAndServers).toEqual([
      { id: "mac-b:server", kind: "server", hostId: "mac-b", targetId: "mac-b", hostName: "Mac B", targetVersion: "0.30.0", status: "update_available" },
      { id: "local:desktop", kind: "app", hostId: "local", targetId: "local", hostName: "local", status: "up_to_date" },
    ]);
    expect(parsed?.runtimes.map((row) => [row.id, row.runtimeLabel, row.status, row.openCodexRole, row.error])).toEqual([
      ["mac-b:opencodex", "OpenCodex", "update_available", "child", undefined],
      ["mac-b:codex", "Codex", "error", undefined, "busy"],
    ]);
    expect(parsed?.timedOutHosts).toEqual(["mac-c"]);
    expect(parsed?.errors).toEqual([{ host: "mac-d", error: "offline", reason: "unreachable" }]);
    expect(parsed?.autoUpdate).toEqual([
      { host: "local", state: { runtimes: true, servers: false, outcome: "waiting", nextAttemptAt: "soon" } },
    ]);
  });

  it("refuses values without update rows", () => {
    expect(parseFleetUpdateCheckResult(null)).toBeNull();
    expect(parseFleetUpdateCheckResult({ result: { checkedAt: "x" } })).toBeNull();
  });
});

describe("parseFleetUpdateApplyResult", () => {
  it("joins server and runtime answers and maps host states", () => {
    expect(
      parseFleetUpdateApplyResult({
        servers: [{ id: "a", status: "updated", fromVersion: "1", toVersion: "2" }],
        runtimes: [
          { id: "b", status: "already_current" },
          { id: "c", status: "skipped", error: "busy" },
        ],
        openCodexOrderEnforced: true,
      }),
    ).toEqual({
      results: [
        { id: "a", ok: true, status: "succeeded", previousVersion: "1", updatedVersion: "2" },
        { id: "b", ok: true, status: "skipped" },
        { id: "c", ok: false, status: "failed", error: "busy" },
      ],
      openCodexOrderEnforced: true,
    });
  });
});

describe("parseSshHostPrepareResult", () => {
  it("turns an unknown status into a failure that names it", () => {
    expect(parseSshHostPrepareResult({ result: { host: "cc-07", status: "exploded" } })).toEqual({
      host: "cc-07",
      status: "failed",
      stage: "exploded",
      version: null,
      serverHealthy: false,
      providersDiagnosed: [],
      error: "exploded",
    });
  });
});

describe("parseOpenCodexSyncResult", () => {
  it("reads the host's opencodexSync value", () => {
    expect(
      parseOpenCodexSyncResult({
        opencodexSync: {
          homeHost: "home",
          syncedHosts: ["a", " "],
          failedHosts: ["b", { host: "c", message: "no", linkMismatch: "other" }],
          deferredHosts: [{ host: "d", reason: "busy", busyThreads: 2 }],
          unknownHosts: [{ host: "e", cause: "timeout" }],
          modelsLoaded: -1,
        },
      }),
    ).toEqual({
      homeHost: "home",
      syncedHosts: ["a"],
      failedHosts: [{ host: "b", error: "" }, { host: "c", error: "no", linkMismatch: "other" }],
      deferredHosts: [{ host: "d", reason: "busy", busyThreads: 2 }],
      unknownHosts: [{ host: "e", cause: "timeout" }],
      modelsLoaded: 0,
    });
  });
});
