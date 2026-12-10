import { describe, expect, it } from "vitest";
import type { LogLine, RequestOpened } from "@goat2/contracts-rs";
import { usageLimitRecovery } from "./usageLimitRecovery.ts";

const request = (id: string, overrides: Partial<RequestOpened> = {}): RequestOpened => ({ requestId: id, runId: null, itemId: null, kind: "usage_limit", summary: "Limited", ...overrides });
const line = (seq: number, body: Record<string, unknown>): LogLine => ({ v: 1, seq, at: `2026-12-01T00:00:0${seq}Z`, ...body }) as LogLine;
const failed = line(2, { type: "run.finished", runId: "r1", outcome: "failed" });
const opened = line(1, { type: "request.opened", ...request("usage_limit:2:r1") });

describe("usageLimitRecovery", () => {
  it("selects expiry, then generation and recency", () => {
    expect(usageLimitRecovery([request("usage_limit:9:r9"), request("usage_limit:1:r1", { expiresAt: "2026-12-02T00:00:00Z" }), request("usage_limit:2:r2", { expiresAt: "2026-12-02T00:00:00Z", context: "The provider did not say when this limit resets; GOAT checks again at the time shown." })], [])).toEqual({ requestId: "usage_limit:2:r2", runId: "r2", summary: "Limited", resetAt: "2026-12-02T00:00:00Z", resetUnknown: true });
  });
  it("uses the latest failed run for a session request", () => {
    expect(usageLimitRecovery([request("usage_limit:session:s1")], [failed])?.runId).toBe("r1");
  });
  it("retains recovery for a withdrawn request but not cancel or a newer run", () => {
    const resolved = (outcome: string) => line(3, { type: "request.resolved", requestId: "usage_limit:2:r1", outcome });
    expect(usageLimitRecovery([], [opened, failed, resolved("withdrawn")])).toMatchObject({ requestId: null, runId: "r1" });
    expect(usageLimitRecovery([], [opened, failed, resolved("cancel")])).toBeNull();
    expect(usageLimitRecovery([], [opened, failed, resolved("withdrawn"), line(4, { type: "run.started", runId: "r2" })])).toBeNull();
    expect(usageLimitRecovery([], [opened, failed, resolved("withdrawn"), line(4, { type: "run.finished", runId: "r2", outcome: "completed" })])).toBeNull();
  });
  it("ignores a limit withdrawn while its run went on to fail for another reason", () => {
    const clearedMidRun = line(2, { type: "request.resolved", requestId: "usage_limit:2:r1", outcome: "withdrawn" });
    expect(usageLimitRecovery([], [opened, clearedMidRun, line(3, { type: "run.finished", runId: "r1", outcome: "failed" })])).toBeNull();
  });
});
