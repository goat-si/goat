import * as Schema from "effect/Schema";
import { IsoDateTime, TrimmedNonEmptyString } from "./baseSchemas.ts";
import { EnvironmentId, ThreadId, RuntimeRequestId } from "./baseSchemas.ts";
import { Handoff } from "./handoff.ts";
import { OrchestrationV2UserInputQuestion } from "./orchestrationV2.ts";
import { ProviderRequestKind, ProviderUserInputAnswers } from "./providerPolicy.ts";
import { PermissionProfile } from "./permissionProfiles.ts";

export const DecisionStatus = Schema.Literals(["open", "answered", "expired", "withdrawn"]);
export const DecisionOption = Schema.Struct({
  id: TrimmedNonEmptyString,
  label: TrimmedNonEmptyString,
  consequence: Schema.String,
});
export const DecisionItem = Schema.Struct({
  id: TrimmedNonEmptyString,
  source: Schema.Literals(["decision", "pending_request"]),
  from: Schema.Struct({
    environmentId: Schema.optionalKey(EnvironmentId),
    threadId: Schema.optionalKey(ThreadId),
    host: Schema.optionalKey(TrimmedNonEmptyString),
    threadTitle: Schema.optionalKey(Schema.String),
    /** The local thread that launched or delegated the asking thread. */
    parentThreadId: Schema.optionalKey(ThreadId),
    parentThreadTitle: Schema.optionalKey(Schema.String),
  }),
  title: TrimmedNonEmptyString,
  context: Schema.String,
  options: Schema.Array(DecisionOption),
  recommended: Schema.NullOr(Schema.String),
  requiredProfile: TrimmedNonEmptyString,
  expiresAt: Schema.NullOr(IsoDateTime),
  status: DecisionStatus,
  answer: Schema.NullOr(Schema.String),
  /** MCP retains the audit actor; authenticated client responses use a person-facing label. */
  answeredBy: Schema.NullOr(Schema.String),
  answeredByLabel: Schema.optionalKey(Schema.String),
  createdAt: IsoDateTime,
  updatedAt: IsoDateTime,
  humanRequired: Schema.Boolean,
  /**
   * Who is asked first while the item is open: the parent agent while the wake it was sent is
   * queued or running and it may answer, otherwise the person. Older servers omit it: person.
   */
  routedTo: Schema.optionalKey(Schema.Literals(["parent", "person"])),
  /** Set once the parent agent handed the item to the person. */
  escalation: Schema.optionalKey(
    Schema.Struct({ by: Schema.String, at: IsoDateTime, reason: Schema.String }),
  ),
  pending: Schema.optionalKey(
    Schema.Struct({
      threadId: ThreadId,
      requestId: RuntimeRequestId,
      questions: Schema.Array(OrchestrationV2UserInputQuestion),
      approval: Schema.optionalKey(
        Schema.Struct({ kind: ProviderRequestKind, prompt: Schema.optionalKey(Schema.String) }),
      ),
    }),
  ),
});
export type DecisionItem = typeof DecisionItem.Type;
export const DecisionListInput = Schema.Struct({
  host: Schema.optionalKey(TrimmedNonEmptyString),
  hosts: Schema.optionalKey(Schema.Array(TrimmedNonEmptyString)),
  status: Schema.optionalKey(DecisionStatus),
  limit: Schema.optionalKey(
    Schema.Number.check(Schema.isInt(), Schema.isBetween({ minimum: 1, maximum: 200 })),
  ),
});
export type DecisionListInput = typeof DecisionListInput.Type;
export const DecisionListResult = Schema.Struct({
  items: Schema.Array(DecisionItem),
  unavailableHosts: Schema.Array(
    Schema.Struct({
      host: TrimmedNonEmptyString,
      code: TrimmedNonEmptyString,
      message: Schema.String,
    }),
  ),
  truncated: Schema.Boolean,
});
export type DecisionListResult = typeof DecisionListResult.Type;
/** An approval handoff a person has not answered, with the names the Inbox shows beside it. */
export const DecisionHandoff = Schema.Struct({
  threadTitle: Schema.String,
  parentThreadId: Schema.optionalKey(ThreadId),
  parentThreadTitle: Schema.optionalKey(Schema.String),
  /** Never carries the person's instructions; those come only from the handoff open RPC. */
  handoff: Handoff,
  botAttentionOwned: Schema.optionalKey(Schema.Boolean),
});
export type DecisionHandoff = typeof DecisionHandoff.Type;
/** Every open item of one environment with its routing; pushed again whenever any of it changes. */
export const DecisionFeed = Schema.Struct({
  items: Schema.Array(DecisionItem),
  /** Every open approval handoff; older servers omit it, so absent means "cannot list". */
  handoffs: Schema.optionalKey(Schema.Array(DecisionHandoff)),
  /** Set when more approvals are open than the feed sends (the newest are sent). */
  handoffsTotal: Schema.optionalKey(Schema.Number),
  handoffRevision: Schema.optionalKey(Schema.Number),
});
export type DecisionFeed = typeof DecisionFeed.Type;
export const DecisionGetInput = Schema.Struct({
  id: TrimmedNonEmptyString,
  host: Schema.optionalKey(TrimmedNonEmptyString),
});
export type DecisionGetInput = typeof DecisionGetInput.Type;
export const DecisionWithdrawInput = Schema.Struct({ id: TrimmedNonEmptyString });
export const DecisionRequestInput = Schema.Struct({
  title: TrimmedNonEmptyString,
  context: Schema.String,
  options: Schema.Array(DecisionOption).check(Schema.isMinLength(1), Schema.isMaxLength(20)),
  recommended: Schema.optionalKey(TrimmedNonEmptyString),
  requiredProfile: TrimmedNonEmptyString,
  expiresAt: Schema.optionalKey(IsoDateTime),
});
export type DecisionRequestInput = typeof DecisionRequestInput.Type;
export const DecisionAnswerInput = Schema.Struct({
  host: Schema.optionalKey(TrimmedNonEmptyString),
  id: TrimmedNonEmptyString,
  optionId: Schema.optionalKey(TrimmedNonEmptyString),
  /**
   * GOAT 2: a durable decision answered in the person's own words instead of an option (host status
   * decisionFreeText). Sent without optionId; the asking thread is told this text as the answer.
   */
  text: Schema.optionalKey(TrimmedNonEmptyString.check(Schema.isMaxLength(4000))),
  answers: Schema.optionalKey(ProviderUserInputAnswers),
  decision: Schema.optionalKey(Schema.Literals(["accept", "decline"])),
  reason: TrimmedNonEmptyString.check(Schema.isMaxLength(2000)),
});
export type DecisionAnswerInput = typeof DecisionAnswerInput.Type;
export const DecisionEscalateInput = Schema.Struct({
  id: TrimmedNonEmptyString,
  reason: TrimmedNonEmptyString.check(Schema.isMaxLength(2000)),
});
export type DecisionEscalateInput = typeof DecisionEscalateInput.Type;
/** The decision id of a projected runtime request. */
export const pendingDecisionId = (threadId: string, requestId: string) =>
  `pending:${encodeURIComponent(threadId)}:${encodeURIComponent(requestId)}`;

// Foreign identity accompanies controls accepted only from an authenticated outside transport.
const transportFields = {
  transportEnvironmentId: Schema.optionalKey(EnvironmentId),
  permissionProfileCeiling: Schema.optionalKey(PermissionProfile),
};
export const DecisionListMcpInput = Schema.Struct({
  ...DecisionListInput.fields,
  ...transportFields,
  launcherEnvironmentId: Schema.optionalKey(EnvironmentId),
  launcherThreadId: Schema.optionalKey(ThreadId),
  localOnly: Schema.optionalKey(Schema.Boolean),
});
export type DecisionListMcpInput = typeof DecisionListMcpInput.Type;
export const DecisionGetMcpInput = Schema.Struct({
  ...DecisionGetInput.fields,
  ...transportFields,
});
export type DecisionGetMcpInput = typeof DecisionGetMcpInput.Type;
export const DecisionAnswerMcpInput = Schema.Struct({
  ...DecisionAnswerInput.fields,
  ...transportFields,
});
export type DecisionAnswerMcpInput = typeof DecisionAnswerMcpInput.Type;
