// Seam (lane F): replaces v1 packages/client-runtime/src/state/threadRequests.ts @916b5cc. v1 threadRequests.ts builds pending requests from v1 thread atoms (entities, runtime). Lifted code imports only the
// two request types below, copied verbatim; GOAT 2 requests come from request.opened lines (ThreadMode request cards).
// The dock's full-access explanation (FULL_ACCESS_OVERRIDE_QUESTION, fullAccessOverrideExplanation) is copied verbatim
// from v1 threadRequests.ts:282; seedUserInputDraftAnswers comes from @goat2/client.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type {
  OrchestrationV2RuntimeRequest,
  OrchestrationV2UserInputQuestion,
  ProviderApprovalFullAccessOverride,
  ProviderApprovalOption,
  ProviderRequestKind,
  RuntimeRequestId,
} from "@goat2/contracts";

// v1 threadRequests.ts:308-311 (verbatim; lane F, gap G6: the decision inbox's thread details).
export interface PendingThreadRequests {
  readonly approvals: ReadonlyArray<ThreadPendingApproval>;
  readonly userInputs: ReadonlyArray<ThreadPendingUserInput>;
}

export interface ThreadPendingApproval {
  readonly requestId: RuntimeRequestId;
  readonly requestKind: ProviderRequestKind;
  readonly createdAt: string;
  readonly detail?: string;
  readonly reason?: string;
  readonly fullAccessOverride?: ProviderApprovalFullAccessOverride;
  readonly appName?: string;
  readonly options?: ReadonlyArray<ProviderApprovalOption>;
  readonly responseCapability: "live" | "not_resumable";
  readonly supportsFeedback?: boolean;
  /**
   * GOAT 2: the text shown may not be all of the request, so the person can decline it and never approve it. "loadable" when
   * the request names an item that is not loaded yet.
   */
  readonly incomplete?: "loadable" | "cut";
}

export interface ThreadUserInputQuestion extends Omit<
  OrchestrationV2UserInputQuestion,
  "multiSelect"
> {
  readonly multiSelect: boolean;
}

export interface ThreadPendingUserInput {
  readonly requestId: RuntimeRequestId;
  readonly createdAt: string;
  readonly questions: ReadonlyArray<ThreadUserInputQuestion>;
  readonly responseCapability: OrchestrationV2RuntimeRequest["responseCapability"]["type"];
  readonly responseMode?: "message";
  readonly resumedAfterRestart?: boolean;
  readonly dismissible: boolean;
}

export function fullAccessOverrideExplanationKey(
  override: ProviderApprovalFullAccessOverride,
): "threadView.fullAccessAskRule" | "threadView.fullAccessSafety" {
  return override === "ask_rule" ? "threadView.fullAccessAskRule" : "threadView.fullAccessSafety";
}

// Moved to @goat2/client (Cut 2B) from v1 threadRequests.ts:313; seeds a question's initialAnswer into its draft.
export { seedUserInputDraftAnswers } from "@goat2/client/user-input-draft";
