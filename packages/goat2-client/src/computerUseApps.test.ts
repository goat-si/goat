// computerUseApps.ts: the C5-47 reply check and capability/name validation.
import { describe, expect, it, vi } from "vitest";
import { parseComputerUseApps, readComputerUseApps, revokeComputerUseApp } from "./computerUseApps.ts";

type Reports = Array<[string, { readonly reqId: string } | undefined]>;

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
});
