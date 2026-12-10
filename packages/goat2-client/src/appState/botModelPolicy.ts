// S5c-C2: the phone's entry to the bot model policy (PRD v3 §2.4 B1-B3): the pure S5c-C1b wire helpers and copy shared
// with the web (@goat2/contracts-rs botModelPolicy.ts / botModelPolicyCopy.ts) and the goat2.* session methods the
// inline dock and Settings call (packages/v1/client-runtime goat2/botModelPolicyMethods.ts). Kept free of session code
// so screens can import it.
import type { ModelSelection, PolicyApprovedFallback, PolicyModelUnavailable } from "@goat2/contracts-rs";

export {
  APPROVED_FALLBACKS_LIMIT,
  approvedFallbacksProblem,
  botApprovedFallbacks,
  confirmedExecution,
  executionCaptionParts,
  modelDockActionLabel,
  modelDockPlan,
  modelDockText,
  policyThreadFacts,
  providerConsent,
  replyCaptionAriaPrefix,
  replyFallbackLabel,
  replyOverrideCandidates,
  replyOverrideModelLabel,
  sameSelection,
} from "@goat2/contracts-rs";
export type {
  ModelDockAction,
  ModelDockCause,
  ModelDockLocale,
  ModelDockPlan,
  ModelSelection as PolicyModelSelection,
  PolicyActualExecution,
  PolicyApprovedFallback,
  PolicyConsent,
  PolicyModelUnavailable,
  PolicyRunRefusal,
  PolicyThreadFacts,
} from "@goat2/contracts-rs";

export const GOAT2_BOT_MODEL_POLICY_METHODS = {
  status: "goat2.botModelPolicy.status",
  watchThread: "goat2.botModelPolicy.watchThread",
  replyOverride: "goat2.botModelPolicy.replyOverride",
  resend: "goat2.botModelPolicy.resend",
  approvedFallbacks: "goat2.botModelPolicy.approvedFallbacks",
  setApprovedFallbacks: "goat2.botModelPolicy.setApprovedFallbacks",
} as const;

export type Goat2PolicyCommandResult =
  | { readonly ok: true }
  | { readonly ok: false; readonly message: string; readonly unavailable: PolicyModelUnavailable | null };

export interface Goat2ReplyOverrideInput {
  readonly threadId: string;
  readonly text: string;
  readonly selection: ModelSelection;
  /** The thread's own provider (an override on another one needs consent, which the dock never offers). */
  readonly threadProvider: string;
  /** The resend request holding the refused input; dropped only after the host took the new input. */
  readonly requestId?: string | null;
  /** Stable for this refusal and model, so a retry after a refused or unknown result is deduplicated by the host. */
  readonly clientRequestId: string;
}

export interface Goat2BotBackups {
  readonly supported: boolean;
  readonly botSelection: ModelSelection | null;
  readonly approvedFallbacks: ReadonlyArray<PolicyApprovedFallback>;
}
