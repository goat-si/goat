import { describe, expect, it } from "vitest";
import {
  parseFleetUpdateApplyResult,
  parseFleetUpdateCheckResult,
  parseSshHostPrepareResult,
} from "./fleetUpdateRpc.ts";

describe("parseFleetUpdateCheckResult", () => {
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
