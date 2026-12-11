import { describe, expect, it } from "vitest";
import {
  cleanupLostResult,
  cleanupRunFailedResult,
  commandTimeoutResult,
  commandValueAnswer,
  failedCommandResult,
  isUnknownOutcome,
  isUnsupportedCommandError,
  noAnswerResult,
  notConnectedResult,
  parseAppearanceRead,
  parseAppearanceUpdate,
  parseErrorAnswer,
  pendingStartResult,
  refusedAnswer,
  uncertainMutationResult,
  uncertainStartResult,
} from "./commandAnswer.ts";
import type { CommandResult } from "./wire.ts";

const ok = (value: unknown): CommandResult => ({ type: "command_result", reqId: "r", ok: true, value } as CommandResult);
const failed = (error: Partial<NonNullable<CommandResult["error"]>>): CommandResult =>
  ({ type: "command_result", reqId: "r", ok: false, error: { code: "internal", reason: "x", message: "", retryable: false, ...error } } as CommandResult);

describe("local command failures", () => {
  it("answers not connected as retryable unavailable", () => {
    expect(notConnectedResult("q1")).toEqual({
      type: "command_result",
      reqId: "q1",
      ok: false,
      error: { code: "unavailable", reason: "not_connected", message: "Not connected to the host.", retryable: true },
    });
  });

  it("answers a forwarded read without answer as an unknown outcome", () => {
    expect(noAnswerResult("q2").error).toEqual({ code: "unknown_outcome", reason: "no_answer", message: "No answer from the host yet.", retryable: false });
  });

  it("times a read out as retryable and a write as an unknown outcome", () => {
    expect(commandTimeoutResult("q", true).error).toEqual({ code: "timeout", reason: "no_answer", message: "Timed out waiting for the host to respond.", retryable: true });
    expect(commandTimeoutResult("q", false).error).toEqual({
      code: "unknown_outcome",
      reason: "no_answer",
      message: "No answer from the host yet; it may still apply. Check before trying again.",
      retryable: false,
    });
  });

  it("wraps any error in a failed command_result", () => {
    const error = { code: "failed_precondition", reason: "remote_unsupported", message: "no", retryable: false } as const;
    expect(failedCommandResult("q", error)).toEqual({ type: "command_result", reqId: "q", ok: false, error });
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

describe("refusals", () => {
  it("recognizes an older host's refusal by code, reason or message", () => {
    expect(isUnsupportedCommandError(undefined)).toBe(false);
    expect(isUnsupportedCommandError({ code: "not_available" as never, reason: "", message: "", retryable: false })).toBe(true);
    expect(isUnsupportedCommandError({ code: "internal", reason: "unsupported", message: "", retryable: false })).toBe(true);
    expect(isUnsupportedCommandError({ code: "internal", reason: "x", message: "unknown variant `read_appearance`", retryable: false })).toBe(true);
    expect(isUnsupportedCommandError({ code: "internal", reason: "x", message: "disk full", retryable: false })).toBe(false);
  });

  it("shapes a failed result into an unsupported flag and keeps the error", () => {
    const error = { code: "internal", reason: "unknown_command", message: "m", retryable: false } as const;
    expect(refusedAnswer(error)).toEqual({ ok: false, unsupported: true, error });
    expect(refusedAnswer(undefined)).toEqual({ ok: false, unsupported: false });
  });

  it("names the command a parse error came from", () => {
    expect(parseErrorAnswer("fleet_update_check")).toEqual({
      ok: false,
      unsupported: false,
      error: { code: "internal", reason: "parse_error", message: "Host returned an unexpected fleet_update_check response.", retryable: false },
    });
  });
});

describe("commandValueAnswer", () => {
  it("returns the keyed value of a successful result", () => {
    expect(commandValueAnswer<{ n: number }>(ok({ identity: { n: 1 } }), "identity", "fallback")).toEqual({ ok: true, value: { n: 1 } });
  });

  it("fails with the host's message, or the fallback when the value is missing", () => {
    expect(commandValueAnswer(failed({ message: "refused", retryable: true }), "identity", "fallback")).toEqual({ ok: false, message: "refused", retryable: true });
    expect(commandValueAnswer(ok({}), "identity", "fallback")).toEqual({ ok: false, message: "fallback", retryable: false });
    expect(commandValueAnswer(ok(undefined), "identity", "fallback")).toEqual({ ok: false, message: "fallback", retryable: false });
  });
});

describe("appearance", () => {
  it("reads the wrapped or bare appearance with defaults", () => {
    expect(parseAppearanceRead({ appearance: { themeMode: "dark", themeId: "t", customThemes: [{ id: "c" }] } })).toEqual({
      themeMode: "dark",
      themeId: "t",
      customThemes: [{ id: "c" }],
    });
    expect(parseAppearanceRead({ activeThemeId: "legacy" })).toEqual({ themeMode: "system", themeId: "legacy", customThemes: [] });
    // Layout slots, history and an open agent theme review survive the read (a window opened mid-review shows it).
    const review = { generation: 2, snapshotId: "s", expiresAt: "2026-12-11T00:00:15.000Z", applied: {} };
    expect(
      parseAppearanceRead({
        appearance: {
          themeMode: "system",
          customThemes: [],
          layout: { composerStyle: "docked" },
          themeHistory: [{ id: "s", savedAt: "2026-12-11T00:00:00.000Z" }],
          themeReview: review,
          themeReviewGeneration: 2,
        },
      }),
    ).toEqual({
      themeMode: "system",
      customThemes: [],
      layout: { composerStyle: "docked" },
      themeHistory: [{ id: "s", savedAt: "2026-12-11T00:00:00.000Z" }],
      themeReview: review,
      themeReviewGeneration: 2,
    });
    expect(parseAppearanceRead({ appearance: null, themeMode: "light" })).toEqual({ themeMode: "light", customThemes: [] });
    expect(parseAppearanceRead({ environmentTheme: { id: "e" }, machineColor: { hue: 1 }, customThemes: "bad" })).toEqual({
      themeMode: "system",
      customThemes: [],
      environmentTheme: { id: "e" },
      machineColor: { hue: 1 },
    });
  });

  it("reads no appearance from a missing or malformed value", () => {
    expect(parseAppearanceRead(undefined)).toBeNull();
    expect(parseAppearanceRead({ appearance: [1] })).toBeNull();
    expect(parseAppearanceRead("dark")).toBeNull();
  });

  it("reads an update's appearance only when it is an object", () => {
    expect(parseAppearanceUpdate({ appearance: { themeMode: "light", customThemes: [] } })).toEqual({ themeMode: "light", customThemes: [] });
    expect(parseAppearanceUpdate({ appearance: [] })).toBeUndefined();
    expect(parseAppearanceUpdate({ themeMode: "light" })).toBeUndefined();
    expect(parseAppearanceUpdate(undefined)).toBeUndefined();
  });
});
