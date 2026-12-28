import { describe, expect, it } from "vitest";

import {
  SUBMISSION_DIAGNOSTICS_SCHEMA_VERSION,
  SubmissionDiagnosticsBuilder,
  canAutoRetryCredentialFill,
  classifyFillOriginRejection,
  isValidLocatorError,
  type LocatorError,
  type SubmissionRejectionReason,
} from "./authDiagnostics.ts";

describe("browser-core auth locator & submission diagnostics", () => {
  it("validates all granular locator_error variants", () => {
    const validErrors: LocatorError[] = [
      { field_id: "password-input-1", reason: "not_user_visible" },
      { reason: "element_not_found" },
      { reason: "unsupported_frame" },
      { reason: "field_type_mismatch" },
      { reason: "field_invalid" },
      { reason: "field_not_editable" },
      { reason: "submit_invalid" },
    ];
    for (const err of validErrors) {
      expect(isValidLocatorError(err)).toBe(true);
    }
    expect(isValidLocatorError({ reason: "not_user_visible" })).toBe(false);
    expect(isValidLocatorError({ field_id: "", reason: "not_user_visible" })).toBe(false);
    expect(isValidLocatorError({ field_id: "x", reason: "element_not_found" })).toBe(false);
    expect(isValidLocatorError({ reason: "unknown_reason" })).toBe(false);
  });

  it("builds ordered non-secret submission_diagnostics with first and terminal rejections", () => {
    const builder = new SubmissionDiagnosticsBuilder("req-auth-1", "private");
    builder.record("prompt", "ok");
    builder.record("settled", "ok");
    builder.record("filling", "retry_scheduled", {
      locator_error: { field_id: "pass-0", reason: "not_user_visible" },
    });
    builder.record("before_submit", "rejected", {
      rejection: "paused_iframe",
    });
    builder.record("submitting", "rejected", {
      rejection: "child_frame_origin",
    });

    const diag = builder.build();
    expect(diag.schema_version).toBe(SUBMISSION_DIAGNOSTICS_SCHEMA_VERSION);
    expect(diag.schema_version).toBe(1);
    expect(diag.request_id).toBe("req-auth-1");
    expect(diag.submission_mode).toBe("private");
    expect(diag.attempt_events.map((e) => e.phase)).toEqual([
      "prompt",
      "settled",
      "filling",
      "before_submit",
      "submitting",
    ]);
    expect(diag.first_rejection).toBe("paused_iframe");
    expect(diag.terminal_rejection).toBe("child_frame_origin");
  });

  it("classifies URL, scheme, origin, and iframe rejections accurately", () => {
    const cases: Array<[Parameters<typeof classifyFillOriginRejection>[0], SubmissionRejectionReason | null]> = [
      [{ requestUrl: "not a url", expectedOrigin: "https://app.example" }, "request_url_invalid"],
      [{ requestUrl: "javascript:alert(1)", expectedOrigin: "https://app.example" }, "request_scheme"],
      [{ requestUrl: "https://evil.example/login", expectedOrigin: "https://app.example" }, "request_origin"],
      [{ requestUrl: "https://app.example/login", expectedOrigin: "https://app.example", isIframe: true, iframePaused: true }, "paused_iframe"],
      [{ requestUrl: "https://app.example/login", expectedOrigin: "https://app.example", isIframe: true, iframeOrigin: "https://other.example" }, "iframe_origin"],
      [{ requestUrl: "https://app.example/login", expectedOrigin: "https://app.example", isIframe: true, isChildFrame: true, iframeOrigin: "https://child.example" }, "child_frame_origin"],
      [{ requestUrl: "https://app.example/login", expectedOrigin: "https://app.example" }, null],
    ];
    for (const [input, expected] of cases) {
      expect(classifyFillOriginRejection(input)).toBe(expected);
    }
  });

  it("enforces retry policy: at most 1 automatic retry ONLY on pre-release locator_error, never after submit_started or origin_changed", () => {
    expect(
      canAutoRetryCredentialFill({
        retryCount: 0,
        locatorError: { reason: "element_not_found" },
        credentialReleased: false,
        submitStarted: false,
        originChanged: false,
      }),
    ).toEqual({ allowed: true });

    // Second retry denied (max 1 automatic retry).
    expect(
      canAutoRetryCredentialFill({
        retryCount: 1,
        locatorError: { reason: "element_not_found" },
        credentialReleased: false,
        submitStarted: false,
        originChanged: false,
      }).allowed,
    ).toBe(false);

    // No locator_error -> no retry.
    expect(
      canAutoRetryCredentialFill({
        retryCount: 0,
        locatorError: null,
        credentialReleased: false,
        submitStarted: false,
        originChanged: false,
      }).allowed,
    ).toBe(false);

    // After credential release -> NEVER auto-retry.
    expect(
      canAutoRetryCredentialFill({
        retryCount: 0,
        locatorError: { reason: "field_invalid" },
        credentialReleased: true,
        submitStarted: false,
        originChanged: false,
      }).allowed,
    ).toBe(false);

    // After submit_started -> NEVER auto-resubmit.
    expect(
      canAutoRetryCredentialFill({
        retryCount: 0,
        locatorError: { reason: "submit_invalid" },
        credentialReleased: false,
        submitStarted: true,
        originChanged: false,
      }).allowed,
    ).toBe(false);

    // After origin_changed -> NEVER auto-resubmit.
    expect(
      canAutoRetryCredentialFill({
        retryCount: 0,
        locatorError: { field_id: "pw", reason: "not_user_visible" },
        credentialReleased: false,
        submitStarted: false,
        originChanged: true,
      }).allowed,
    ).toBe(false);
  });
});
