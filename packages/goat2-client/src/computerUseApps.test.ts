// computerUseApps.ts: the C5-47 reply check, the list/revoke command payloads, the report on a malformed reply and the
// retry classification of refused list commands.
import type { CommandError } from "@goat2/contracts-rs";
import { describe, expect, it, vi } from "vitest";
import {
  ComputerUseAppsError,
  isRetryableComputerUseAppsError,
  parseComputerUseApps,
  readComputerUseApps,
  revokeComputerUseApp,
} from "./computerUseApps.ts";
import type { CommandResult } from "./wire.ts";

type Reports = Array<[string, { readonly reqId: string } | undefined]>;

const ok = (reqId: string, value: unknown): CommandResult =>
  ({ type: "command_result", reqId, ok: true, value }) as unknown as CommandResult;
const refused = (code: CommandError["code"], reason: string, retryable: boolean): CommandResult =>
  ({ type: "command_result", reqId: `r-${code}`, ok: false, error: { code, reason, message: "Refused", retryable } }) as unknown as CommandResult;

function recorder() {
  const reports: Reports = [];
  return { reports, report: (message: string, detail: { readonly reqId: string } | undefined) => reports.push([message, detail]) };
}

describe("parseComputerUseApps", () => {
  it("accepts a bounded, unique, thread-scoped app list", () => {
    expect(parseComputerUseApps({ threadId: "t-1", apps: [{ app: "Notes" }, { app: "Safari" }] }, "t-1")).toEqual({
      threadId: "t-1",
      apps: [{ app: "Notes" }, { app: "Safari" }],
    });
    expect(parseComputerUseApps({ threadId: "t-1", apps: [{ app: "Notes", extra: 1 }] }, "t-1")).toEqual({
      threadId: "t-1",
      apps: [{ app: "Notes" }],
    });
  });

  it("rejects other threads, duplicates, bad names, oversized lists and non-records", () => {
    expect(parseComputerUseApps({ threadId: "t-2", apps: [{ app: "Notes" }] }, "t-1")).toBeNull();
    expect(parseComputerUseApps({ threadId: "t-1", apps: [{ app: "Notes" }, { app: "Notes" }] }, "t-1")).toBeNull();
    for (const app of [" Notes", "Notes\n", "", "a\u2028b", "x".repeat(257), 7]) {
      expect(parseComputerUseApps({ threadId: "t-1", apps: [{ app }] }, "t-1")).toBeNull();
    }
    expect(parseComputerUseApps({ threadId: "t-1", apps: [{ app: "x".repeat(256) }] }, "t-1")).not.toBeNull();
    const many = Array.from({ length: 257 }, (_, i) => ({ app: `App ${i}` }));
    expect(parseComputerUseApps({ threadId: "t-1", apps: many }, "t-1")).toBeNull();
    expect(parseComputerUseApps({ threadId: "t-1", apps: many.slice(0, 256) }, "t-1")?.apps).toHaveLength(256);
    expect(parseComputerUseApps({ threadId: "t-1", apps: null }, "t-1")).toBeNull();
    expect(parseComputerUseApps([], "t-1")).toBeNull();
    expect(parseComputerUseApps(null, "t-1")).toBeNull();
  });
});

describe("readComputerUseApps and revokeComputerUseApp", () => {
  it("send nothing while the host capability is off", async () => {
    const { reports, report } = recorder();
    const command = vi.fn();
    expect(await readComputerUseApps(false, "t-1", command, report)).toBeNull();
    await expect(revokeComputerUseApp(false, "t-1", "Notes", command, report)).rejects.toThrow(/not available/i);
    await expect(revokeComputerUseApp(true, "t-1", " Notes", command, report)).rejects.toThrow("Invalid app name.");
    expect(command).not.toHaveBeenCalled();
    expect(reports).toEqual([]);
  });

  it("send the exact payloads and report a malformed reply with its reqId before throwing", async () => {
    const { reports, report } = recorder();
    const command = vi
      .fn()
      .mockResolvedValueOnce(ok("r1", { computerUseApps: { threadId: "t-1", apps: [{ app: "Notes" }] } }))
      .mockResolvedValueOnce(ok("r2", { computerUseApps: { threadId: "t-1", apps: [] } }))
      .mockResolvedValueOnce(ok("r3", { computerUseApps: { threadId: "t-other", apps: [] } }))
      .mockResolvedValueOnce(ok("r4", {}));

    expect(await readComputerUseApps(true, "t-1", command, report)).toEqual({ threadId: "t-1", apps: [{ app: "Notes" }] });
    expect(command).toHaveBeenNthCalledWith(1, { type: "list_computer_use_apps", threadId: "t-1" });
    expect(await revokeComputerUseApp(true, "t-1", "Notes", command, report, "req-revoke-1")).toEqual({ threadId: "t-1", apps: [] });
    expect(command).toHaveBeenNthCalledWith(2, { type: "revoke_computer_use_app", threadId: "t-1", app: "Notes" }, "req-revoke-1");
    expect(reports).toEqual([]);

    const invalid = await readComputerUseApps(true, "t-1", command, report).catch((e: unknown) => e);
    expect(invalid).toBeInstanceOf(ComputerUseAppsError);
    expect(invalid).toMatchObject({ message: "Could not load approved apps.", code: "invalid_response", reason: null, retryable: false });
    await expect(revokeComputerUseApp(true, "t-1", "Notes", command, report)).rejects.toThrow("Could not verify revoked app access.");
    expect(reports).toEqual([
      ["Invalid computer-use apps response", { reqId: "r3" }],
      ["Invalid computer-use apps response after revoke", { reqId: "r4" }],
    ]);
  });

  it("surface a refused revoke with the host's message or the default", async () => {
    const { report } = recorder();
    const command = vi
      .fn()
      .mockResolvedValueOnce(refused("permission_denied", "denied", false))
      .mockResolvedValueOnce({ type: "command_result", reqId: "r", ok: false } as unknown as CommandResult);
    await expect(revokeComputerUseApp(true, "t-1", "Notes", command, report)).rejects.toThrow("Refused");
    await expect(revokeComputerUseApp(true, "t-1", "Notes", command, report)).rejects.toThrow("Could not revoke app access.");
  });

  it("classify refused lists: client errors and not_available are final, timeout/unavailable/internal retry", async () => {
    const { report } = recorder();
    const command = vi.fn();
    const failure = async (result: CommandResult) => {
      command.mockResolvedValueOnce(result);
      const err = await readComputerUseApps(true, "t-1", command, report).catch((e: unknown) => e);
      expect(err).toBeInstanceOf(ComputerUseAppsError);
      return err as ComputerUseAppsError;
    };
    for (const code of ["permission_denied", "unauthenticated", "invalid_request", "not_found", "conflict", "failed_precondition", "expired", "cancelled"] as const) {
      const err = await failure(refused(code, code, true));
      expect({ code: err.code, reason: err.reason, retryable: isRetryableComputerUseAppsError(err) }).toEqual({ code, reason: code, retryable: false });
    }
    expect((await failure(refused("unavailable", "not_available", true))).retryable).toBe(false);
    for (const code of ["timeout", "unavailable", "internal"] as const) {
      expect((await failure(refused(code, "transient", false))).retryable).toBe(true);
    }
    const bare = await failure({ type: "command_result", reqId: "r", ok: false } as unknown as CommandResult);
    expect({ message: bare.message, code: bare.code, reason: bare.reason, retryable: bare.retryable }).toEqual({
      message: "Could not load approved apps.",
      code: "unavailable",
      reason: null,
      retryable: true,
    });
    expect(isRetryableComputerUseAppsError(new Error("network offline"))).toBe(true);
  });
});
