import { describe, expect, it } from "vitest";
import {
  cleanupLostResult,
  cleanupRunFailedResult,
  commandTimeoutResult,
  isUnknownOutcome,
  pendingStartResult,
  uncertainMutationResult,
  uncertainStartResult,
} from "./commandAnswer.ts";
import type { CommandResult } from "./wire.ts";

const ok = (value: unknown): CommandResult => ({ type: "command_result", reqId: "r", ok: true, value } as CommandResult);
const failed = (error: Partial<NonNullable<CommandResult["error"]>>): CommandResult =>
  ({ type: "command_result", reqId: "r", ok: false, error: { code: "internal", reason: "x", message: "", retryable: false, ...error } } as CommandResult);

describe("local command failures", () => {
  it("times a read out as retryable and a write as an unknown outcome", () => {
    expect(commandTimeoutResult("q", true).error).toEqual({ code: "timeout", reason: "no_answer", message: "Timed out waiting for the host to respond.", retryable: true });
    expect(commandTimeoutResult("q", false).error).toEqual({
      code: "unknown_outcome",
      reason: "no_answer",
      message: "No answer from the host yet; it may still apply. Check before trying again.",
      retryable: false,
    });
  });

  it("refuses a repeated start or mutation with its request key", () => {
    expect(uncertainStartResult("q", "key-1").error?.message).toBe(
      "This thread may have started. Check the sidebar for it. This draft cannot be started again, but you can start a different draft. Request key: key-1",
    );
    expect(uncertainStartResult("q", "key-1").error).toMatchObject({ code: "unknown_outcome", reason: "unknown_outcome", retryable: false });
    expect(pendingStartResult("q").error?.message).toBe("The previous thread start is still pending. Wait for its result before starting another.");
    expect(uncertainMutationResult("q", "key-2").error?.message).toBe(
      "The previous action may have completed. Check its state before trying again. Request key: key-2",
    );
  });

  it("reads an unknown outcome from the code or the reason, only on a failure", () => {
    expect(isUnknownOutcome(failed({ code: "unknown_outcome" }))).toBe(true);
    expect(isUnknownOutcome(failed({ reason: "unknown_outcome" }))).toBe(true);
    expect(isUnknownOutcome(failed({ code: "timeout" }))).toBe(false);
    expect(isUnknownOutcome(ok({}))).toBe(false);
  });

  it("ends a followed cleanup run as lost or failed", () => {
    expect(cleanupLostResult("q").error).toEqual({
      code: "unknown_outcome",
      reason: "no_answer",
      message: "Lost the connection while cleanup ran; it may still finish. Check before trying again.",
      retryable: false,
    });
    expect(cleanupRunFailedResult("q", "disk busy").error).toEqual({ code: "internal", reason: "cleanup_failed", message: "disk busy", retryable: true });
  });
});
