import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";

import { OrchestratorMcpFailure } from "../orchestratorMcpFailure.ts";
import { SecretRequestError } from "../secretRequest.ts";
import {
  AgentSurfaceResult,
  type CallContext,
  classifyFailure,
  fromFailure,
  fromToolResult,
  settlementOf,
} from "./envelope.ts";

const isResult = Schema.is(AgentSurfaceResult);
const encodeOrchestratorFailure = Schema.encodeSync(OrchestratorMcpFailure);
const encodeSecretError = Schema.encodeSync(SecretRequestError);

const read: CallContext = { effect: "read" };
const write: CallContext = { effect: "write" };
const keyedWrite: CallContext = { effect: "write", deduplicated: true };

const text = (value: unknown) => ({
  type: "text",
  text: typeof value === "string" ? value : JSON.stringify(value),
});
const errorOf = (result: AgentSurfaceResult) => {
  expect(isResult(result)).toBe(true);
  if (result.status !== "error") throw new Error(`expected error, got ${result.status}`);
  return result.error;
};
const failed = (failure: unknown, context: CallContext) =>
  errorOf(fromToolResult({ isError: true, content: [text(failure)] }, context));

describe("fromToolResult classification, retryability, and handoffs", () => {
  it("classifies structured failures by code/reason/tag, never by plain-text wording, and leaves unknown tags internal", () => {
    for (const [code, expected] of [
      ["capability_denied", "permission_denied"],
      ["thread_credential_required", "unauthenticated"],
      ["thread_not_found", "not_found"],
      ["thread_not_sendable", "conflict"],
      ["host_pressure", "resource_exhausted"],
      ["target_required", "invalid_request"],
      ["orchestration_error", "internal"],
    ] as const) {
      expect(
        failed(encodeOrchestratorFailure(new OrchestratorMcpFailure({ code, message: "no" })), read),
      ).toMatchObject({ code: expected, reason: code, message: "no" });
    }
    expect(
      failed(encodeSecretError(new SecretRequestError({ reason: "ref_expired" })), read),
    ).toMatchObject({ code: "expired", reason: "ref_expired" });
    expect(classifyFailure("SomethingNewTimeoutError", "SomethingNewTimeoutError")).toEqual({
      code: "internal",
    });
    const message = "MCP credential does not grant the pull-requests capability.";
    expect(failed(message, write)).toEqual({
      code: "internal",
      reason: "tool_error",
      message,
      retryable: false,
    });
    expect(failed(message, read).retryable).toBe(true);
  });

  it("computes retryable and unknown_outcome from call effect and mayHaveStarted, never code alone", () => {
    const hostDown = encodeOrchestratorFailure(
      new OrchestratorMcpFailure({ code: "host_unavailable", message: "Gone." }),
    );
    expect(failed(hostDown, read).retryable).toBe(true);
    expect(failed(hostDown, write).retryable).toBe(false);
    expect(failed(hostDown, keyedWrite).retryable).toBe(true);

    const pressure = encodeOrchestratorFailure(
      new OrchestratorMcpFailure({ code: "host_pressure", message: "Busy." }),
    );
    expect(failed(pressure, write)).toMatchObject({ code: "resource_exhausted", retryable: true });

    const uncertain = encodeOrchestratorFailure(
      new OrchestratorMcpFailure({
        code: "orchestration_error",
        message: "Calling goat_thread_launch on box failed.",
        reason: "ssh_failed",
        mayHaveStarted: true,
      }),
    );
    expect(failed(uncertain, keyedWrite)).toEqual({
      code: "unknown_outcome",
      reason: "ssh_failed",
      message: "Calling goat_thread_launch on box failed.",
      retryable: false,
      details: { mayHaveStarted: true },
    });
    expect(
      failed({ _tag: "SshWorkspaceError", stage: "launch", code: "launch_uncertain" }, keyedWrite),
    ).toMatchObject({ code: "unknown_outcome", retryable: false });
  });

  it("classifies wrapped domain reasons, structuredContent errors, and embedded refusals", () => {
    const wrapped = (fields: Partial<ConstructorParameters<typeof OrchestratorMcpFailure>[0]>) =>
      encodeOrchestratorFailure(
        new OrchestratorMcpFailure({ code: "orchestration_error", message: "No.", ...fields }),
      );
    expect(failed(wrapped({ reason: "billing_required" }), write)).toMatchObject({
      code: "failed_precondition",
      reason: "billing_required",
      retryable: false,
    });
    expect(
      failed(wrapped({ reason: "remote_refused", remoteCode: "thread_not_found" }), read),
    ).toMatchObject({
      code: "not_found",
      reason: "remote_refused",
      details: { remoteCode: "thread_not_found" },
    });
    expect(
      errorOf(
        fromToolResult(
          {
            isError: true,
            structuredContent: {
              error: {
                _tag: "OrchestratorMcpFailure",
                operation: "screenshot",
                code: "thread_credential_required",
                message: "This tool acts as the calling GOAT thread.",
              },
            },
            content: [text("This tool acts as the calling GOAT thread.")],
          },
          read,
        ),
      ),
    ).toMatchObject({ code: "unauthenticated", reason: "thread_credential_required" });
    expect(
      errorOf(
        fromToolResult(
          {
            structuredContent: { kind: "error", code: "host_unreachable", message: "Down." },
            content: [],
          },
          write,
        ),
      ),
    ).toEqual({
      code: "unavailable",
      reason: "host_unreachable",
      message: "Down.",
      retryable: false,
    });
    expect(
      errorOf(
        fromToolResult(
          {
            structuredContent: {
              kind: "refused",
              reason: "held",
              message: "Held.",
              holderThreadId: "t",
            },
            content: [],
          },
          write,
        ),
      ),
    ).toMatchObject({ code: "conflict", reason: "held", details: { holderThreadId: "t" } });
  });

  it("returns needs_human only with a valid handoff and maps next.call through pathOf", () => {
    const handoff = {
      handoffId: "turn-item:handoff:1",
      kind: "approval",
      title: "Turn on Cursor Cloud?",
      state: "pending",
      expiresAt: "2026-10-23T00:30:00.000Z",
      targetPath: "provider.setup",
    };
    const pathOf = (name: string) =>
      name === "goat_provider_addable_list" ? "provider.addable_list" : undefined;
    expect(
      fromToolResult(
        {
          structuredContent: {
            kind: "needs_human",
            handoff,
            next: { after: "approval", call: "goat_provider_addable_list" },
          },
          content: [],
        },
        { effect: "write", pathOf },
      ),
    ).toEqual({
      status: "needs_human",
      handoff,
      next: { after: "approval", path: "provider.addable_list" },
    });
    const invalid = { kind: "needs_human", handoff: { handoffId: "x" } };
    expect(fromToolResult({ structuredContent: invalid, content: [] }, read)).toEqual({
      status: "ok",
      value: invalid,
    });
  });
});

describe("settlementOf idempotency safety", () => {
  const failed = (code: string, extra: Record<string, unknown> = {}) =>
    fromFailure({ _tag: "OrchestratorMcpFailure", code, message: code, ...extra }, write);

  it("frees a key only after a transient refusal that ran nothing and keeps uncertain outcomes unknown", () => {
    expect(settlementOf({ status: "ok", value: 1 })).toBe("completed");
    expect(settlementOf(failed("host_pressure"))).toBe("released");
    expect(settlementOf(failed("provider_unavailable"))).toBe("released");
    expect(
      settlementOf(failed("provider_unavailable", { classification: "provider_cli_missing" }), {
        _tag: "OrchestratorMcpFailure",
        code: "provider_cli_missing",
      }),
    ).toBe("released");
    expect(settlementOf(failed("capability_denied"))).toBe("completed");
    expect(settlementOf(failed("host_unavailable"))).toBe("unknown");
    expect(settlementOf(failed("conflict", { mayHaveStarted: true }))).toBe("unknown");
    expect(
      settlementOf(failed("invalid_request"), {
        _tag: "OrchestratorMcpFailure",
        code: "launch_uncertain",
      }),
    ).toBe("unknown");
  });
});
