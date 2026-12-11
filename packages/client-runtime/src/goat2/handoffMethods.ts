import {
  EnvironmentId,
  Handoff,
  HandoffError,
  HandoffOpenResult,
  PREVIEW_HANDOFF_PATH,
  ProviderInstanceId,
  SecretRequestError,
  ThreadId,
  TurnItemId,
  WS_METHODS,
  type HandoffErrorReason,
  type HandoffReadInput,
  type HandoffRespondInput,
  type HandoffState,
  type SecretRequestAnswerInput,
  type SecretRequestFailureReason,
} from "@goat2/contracts";
import type { RequestOutcomeKnown, SecretRequestAnswer } from "@goat2/contracts-rs";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import {
  clearGoat2OpenRequest,
  getGoat2OpenRequest,
  type Goat2Wire,
} from "./threadRegistry.ts";
import { wireThread } from "./remoteThreadIdentity.ts";
import { Goat2CommandError, Goat2WireClosedError } from "./wire.ts";

const KNOWN_SECRET_REASONS: ReadonlySet<string> = new Set<SecretRequestFailureReason>([
  "answer_mismatch",
  "login_ref",
  "card_ref",
  "invalid_card",
  "invalid_authenticator_setup_key",
  "load_failed",
  "not_found",
  "already_answered",
  "agent_stopped",
  "store_failed",
  "reference_unreadable",
  "record_failed",
  "invalid_ref",
  "read_failed",
  "ref_unavailable",
  "ref_expired",
  "consume_failed",
  "not_a_file_request",
  "origin_required",
  "origin_mismatch",
  "origin_bound",
  "too_short_for_sign_in",
]);

function mapSecretError(error: unknown): SecretRequestError {
  if (error instanceof SecretRequestError) return error;
  if (error instanceof Goat2CommandError) {
    if (KNOWN_SECRET_REASONS.has(error.reason)) {
      return new SecretRequestError({
        reason: error.reason as SecretRequestFailureReason,
        cause: error,
      });
    }
    if (error.code === "not_found" || error.reason === "request_not_found") {
      return new SecretRequestError({ reason: "not_found", cause: error });
    }
    if (error.code === "conflict") {
      return new SecretRequestError({ reason: "already_answered", cause: error });
    }
    if (error.code === "invalid_request") {
      return new SecretRequestError({ reason: "answer_mismatch", cause: error });
    }
    if (
      error.code === "not_allowed" ||
      error.code === "unsupported" ||
      error.code === "unavailable" ||
      error.reason === "not_allowed" ||
      error.reason === "not_available"
    ) {
      return new SecretRequestError({
        reason: "load_failed",
        cause: new Error("Secret requests are not supported on this connection"),
      });
    }
  }
  return new SecretRequestError({ reason: "store_failed", cause: error });
}

function mapHandoffError(error: unknown): HandoffError {
  if (error instanceof HandoffError) return error;
  if (error instanceof Goat2CommandError) {
    let reason: HandoffErrorReason = "unavailable";
    if (error.code === "not_found" || error.reason === "request_not_found") reason = "not_found";
    else if (error.reason === "expired") reason = "expired";
    else if (error.code === "conflict") reason = "conflict";
    else if (error.code === "invalid_request") reason = "invalid_request";
    return new HandoffError({ reason, detail: error.message, cause: error });
  }
  if (error instanceof Goat2WireClosedError) {
    return new HandoffError({ reason: "unavailable", detail: error.reason, cause: error });
  }
  return new HandoffError({ reason: "unavailable", cause: error });
}

function toWireSecretAnswer(answer: SecretRequestAnswerInput["answer"]): SecretRequestAnswer {
  switch (answer.type) {
    case "save":
      return { type: "save", secret: answer.secret };
    case "save_login":
      return {
        type: "save_login",
        username: answer.username,
        password: answer.password,
        ...(answer.authenticatorSetupKey !== undefined
          ? { authenticatorSetupKey: answer.authenticatorSetupKey }
          : {}),
      };
    case "save_card":
      return {
        type: "save_card",
        number: answer.number,
        expiryMonth: answer.expiryMonth,
        expiryYear: answer.expiryYear,
        cvc: answer.cvc,
        name: answer.name,
      };
    case "decline":
      return { type: "decline" };
    case "reference":
      return {
        type: "reference",
        reference: {
          provider: answer.reference.provider,
          reference: answer.reference.reference,
        },
      };
  }
}

export function answerGoat2SecretRequest(
  wire: Goat2Wire,
  input: SecretRequestAnswerInput,
): Effect.Effect<void, SecretRequestError> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    if (!hello.hello.capabilities.includes("secret_requests")) {
      return yield* Effect.fail(
        new SecretRequestError({
          reason: "load_failed",
          cause: new Error("Secret requests are not supported on this connection"),
        }),
      );
    }
    const target = wireThread(input.threadId, wire);
    const remoteSecretAnswers = (
      wire as { readonly remoteSecretAnswers?: () => boolean | null }
    ).remoteSecretAnswers;
    if (target.machine !== undefined && remoteSecretAnswers?.() !== true) {
      return yield* Effect.fail(
        new SecretRequestError({
          reason: "load_failed",
          cause: new Error(
            `Update GOAT 2 on the paired host to answer secret requests on ${target.machine.name || target.machine.nodeId}.`,
          ),
        }),
      );
    }
    yield* wire.command({
      type: "answer_secret_request",
      ...target,
      requestId: input.turnItemId,
      answer: toWireSecretAnswer(input.answer),
    });
    clearGoat2OpenRequest(wire, input.threadId, input.turnItemId);
  }).pipe(Effect.mapError(mapSecretError));
}

function buildProjectedHandoff(input: {
  readonly environmentId: string;
  readonly threadId: string;
  readonly handoffId: string;
  readonly state: HandoffState;
  readonly title?: string | undefined;
  readonly reason?: string | undefined;
  readonly targetKind?: string | undefined;
  readonly expiresAt?: string | undefined;
  readonly createdAt?: string | undefined;
}): Handoff {
  const now = DateTime.nowUnsafe();
  const createdAt = input.createdAt ? DateTime.makeUnsafe(input.createdAt) : now;
  const expiresAt = input.expiresAt ? DateTime.makeUnsafe(input.expiresAt) : null;
  const resolved = input.state !== "pending" && input.state !== "opened";
  const desktopPurpose =
    input.targetKind === "desktop"
      ? (input.reason?.trim() || input.title?.trim() || "Finish a step on this computer")
      : undefined;
  return Schema.decodeUnknownSync(Handoff)({
    handoffId: TurnItemId.make(input.handoffId),
    kind: "approval",
    title: input.title?.trim() || "Finish a step",
    reason: input.reason ?? "",
    requestedBy: {
      threadId: ThreadId.make(input.threadId),
      providerInstanceId: ProviderInstanceId.make("codex"),
      path: PREVIEW_HANDOFF_PATH,
    },
    target: {
      environmentId: EnvironmentId.make(input.environmentId),
      path: PREVIEW_HANDOFF_PATH,
    },
    dedupeKey: input.handoffId,
    state: input.state,
    expiresAt,
    createdAt,
    ...(resolved ? { resolvedAt: now } : {}),
    actor: { type: "agent", threadId: ThreadId.make(input.threadId) },
    ...(desktopPurpose !== undefined
      ? { computerUseForeground: { purpose: desktopPurpose, target: "desktop" as const } }
      : {}),
  });
}

export function openGoat2Handoff(
  wire: Goat2Wire,
  input: HandoffReadInput,
): Effect.Effect<typeof HandoffOpenResult.Type, HandoffError> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    yield* wire.command({
      type: "handoff_take_over",
      ...wireThread(input.threadId, wire),
      requestId: input.handoffId,
    });
    const req = getGoat2OpenRequest(wire, input.threadId, input.handoffId);
    const title = req?.handoff?.title ?? req?.summary ?? "Finish a step";
    const location = req?.handoff?.location ?? "The agent's workspace";
    const handoff = buildProjectedHandoff({
      environmentId: hello.environmentId,
      threadId: input.threadId,
      handoffId: input.handoffId,
      state: "opened",
      title,
      reason: req?.context ?? location,
      targetKind: req?.handoff?.target.kind,
      expiresAt: req?.expiresAt,
      createdAt: req?.openedAt ?? undefined,
    });
    return {
      handoff,
      human: { location },
    };
  }).pipe(Effect.mapError(mapHandoffError));
}

function outcomeForHandoffAction(action: HandoffRespondInput["action"]): RequestOutcomeKnown {
  switch (action) {
    case "completed":
      return "accept";
    case "declined":
      return "decline";
    case "cancelled":
      return "cancel";
    case "opened":
      return "accept";
  }
}

export function respondGoat2Handoff(
  wire: Goat2Wire,
  input: HandoffRespondInput,
): Effect.Effect<Handoff, HandoffError> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    const req = getGoat2OpenRequest(wire, input.threadId, input.handoffId);
    if (input.action === "opened") {
      yield* wire.command({
        type: "handoff_take_over",
        ...wireThread(input.threadId, wire),
        requestId: input.handoffId,
      });
    } else {
      yield* wire.command({
        type: "resolve_request",
        ...wireThread(input.threadId, wire),
        requestId: input.handoffId,
        outcome: outcomeForHandoffAction(input.action),
      });
      clearGoat2OpenRequest(wire, input.threadId, input.handoffId);
    }
    return buildProjectedHandoff({
      environmentId: hello.environmentId,
      threadId: input.threadId,
      handoffId: input.handoffId,
      state: input.action,
      title: req?.handoff?.title ?? req?.summary,
      reason: req?.context ?? req?.handoff?.location,
      targetKind: req?.handoff?.target.kind,
      expiresAt: req?.expiresAt,
      createdAt: req?.openedAt ?? undefined,
    });
  }).pipe(Effect.mapError(mapHandoffError));
}

export const registerGoat2HandoffMethods = () => ({
  [WS_METHODS.secretsAnswerRequest]: (wire: Goat2Wire, input: unknown) =>
    answerGoat2SecretRequest(wire, input as SecretRequestAnswerInput),
  [WS_METHODS.handoffsOpen]: (wire: Goat2Wire, input: unknown) =>
    openGoat2Handoff(wire, input as HandoffReadInput),
  [WS_METHODS.handoffsRespond]: (wire: Goat2Wire, input: unknown) =>
    respondGoat2Handoff(wire, input as HandoffRespondInput),
});
