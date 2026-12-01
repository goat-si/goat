// GOAT 2 seam (lane F, needs-you dock): GOAT 2's open requests -> v1's pending approvals and questions,
// the shapes v1's composer panels read (ComposerPendingApprovalPanel / Actions, ComposerPendingUserInputPanel).
// Oldest first, as v1 shows them (approvals before questions is the dock's choice).
// - approval: request.opened kind approval + its approval_request item (kind, prompt, reason, the engine's options).
// - question: kind question + its user_input_request item (v1's question shape, copied from v1 in the contracts).
// - decision (bot): a one-question, choice-only user input; each option's consequence is its description and the
//   recommended one is marked. Answers go back as decided + optionId.
// - signin: an interactive sign-in confirmation drawer answered with outcome accept or cancel and NO answers payload
//   (so credentials are never persisted into RequestResolved in the thread log; typed credentials belong strictly in
//   provider_auth_respond / answer_secret_request).
// Every request is "live" and dismissible: the host closes requests an engine can no longer answer, and every
// question / decision accepts cancel (P2-E). Feedback on decline does not reach engines yet: supportsFeedback false.
// The waiting item is the request's own (a runless engine ask carries it on request.opened) or the item.completed line
// it names. A request whose item is not loaded yet (an older page) fails closed: it docks with its summary, can only be
// dismissed, and no answer is built for it (unloaded); the dock loads older pages to find the item.
import { RuntimeRequestId, type ProviderApprovalOption, type ProviderRequestKind } from "@goat/contracts";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { ThreadPendingApproval, ThreadPendingUserInput, ThreadUserInputQuestion } from "@goat/client-runtime/state/thread-requests";
import type { RequestOpened, TurnItem } from "../../../../host/wire.ts";

export type Goat2OpenRequest = RequestOpened & {
  readonly at?: string;
  readonly requiredProfile?: string | null;
};

export interface Goat2DockRequests {
  readonly approvals: ReadonlyArray<ThreadPendingApproval>;
  readonly userInputs: ReadonlyArray<ThreadPendingUserInput>;
  /** Bot decisions: request id -> the option ids offered (each option's v1 value is its id). */
  readonly decisionOptionIds: ReadonlyMap<string, ReadonlyMap<string, string>>;
  /** Bot decisions that declare a requiredProfile (e.g. "person", "owner"). */
  readonly decisionRequiredProfiles: ReadonlyMap<string, string>;
  /** GOAT 2 resend asks (answered resend / dropped). */
  readonly resendRequests: ReadonlySet<string>;
  /** Provider sign-in asks (confirmed with outcome accept or cancelled with outcome cancel; never sends answers). */
  readonly signinRequests: ReadonlySet<string>;
  /** Requests whose waiting item is not loaded: shown, dismissible, never answered. */
  readonly unloaded: ReadonlySet<string>;
}

export const DECISION_QUESTION_ID = "decision";
/** Approval decisions this client can send (contracts RequestOutcomeKnown); an engine may offer newer ones. */
export const KNOWN_APPROVAL_DECISIONS: ReadonlySet<string> = new Set([
  "accept",
  "acceptForSession",
  "acceptAlways",
  "decline",
  "cancel",
]);
export const RESEND_QUESTION_ID = "resend";
export const SIGNIN_QUESTION_ID = "signin";
const RESEND_LABEL = "Resend";
const DROP_LABEL = "Drop";
export const SIGNIN_ACCEPT_LABEL = "Continue";
export const SIGNIN_CANCEL_LABEL = "Cancel";

function knownOptions(
  options: ReadonlyArray<{ readonly decision: string; readonly label: string }>,
): ReadonlyArray<ProviderApprovalOption> {
  const known = options.filter((o) => KNOWN_APPROVAL_DECISIONS.has(o.decision)) as unknown as ReadonlyArray<ProviderApprovalOption>;
  return known.length > 0 ? known : [{ decision: "cancel", label: "Dismiss" }];
}

function question(q: {
  id: string;
  header: string;
  question: string;
  options: ReadonlyArray<{ label: string; description: string; value?: string; preview?: string }>;
  multiSelect?: boolean;
  allowCustomAnswer?: boolean;
  initialAnswer?: string;
  required?: boolean;
}): ThreadUserInputQuestion {
  return {
    ...q,
    options: q.options.map((o) => ({ ...o })),
    multiSelect: q.multiSelect ?? false,
  } as ThreadUserInputQuestion;
}

export function dockRequests(
  open: ReadonlyArray<Goat2OpenRequest>,
  items: Readonly<Record<string, TurnItem>>,
): Goat2DockRequests {
  const approvals: ThreadPendingApproval[] = [];
  const userInputs: ThreadPendingUserInput[] = [];
  const decisionOptionIds = new Map<string, ReadonlyMap<string, string>>();
  const decisionRequiredProfiles = new Map<string, string>();
  const resendRequests = new Set<string>();
  const signinRequests = new Set<string>();
  const unloaded = new Set<string>();
  const notLoaded = (requestId: RuntimeRequestId, createdAt: string, header: string, summary: string) => {
    unloaded.add(requestId);
    userInputs.push({
      requestId,
      createdAt,
      questions: [question({ id: `unloaded:${requestId}`, header, question: summary, options: [], allowCustomAnswer: false })],
      responseCapability: "not_resumable",
      dismissible: true,
    });
  };
  for (const r of open) {
    const requestId = RuntimeRequestId.make(r.requestId);
    const createdAt = r.at ?? "";
    const item = r.item ?? items[r.requestId];
    if (r.kind === "approval") {
      const a = item && isKnownTurnItem(item) && item.type === "approval_request" ? item : null;
      if (!a) {
        notLoaded(requestId, createdAt, "Approval", r.summary);
        continue;
      }
      approvals.push({
        requestId,
        requestKind: a.requestKind as ProviderRequestKind,
        createdAt,
        ...(a.prompt !== undefined ? { detail: a.prompt } : {}),
        ...(a.reason ? { reason: a.reason } : {}),
        // Only decisions this client knows are offered: a newer one is never sent. If the engine offered only newer
        // ones, the person can still dismiss (cancel), never approve something the engine did not offer.
        ...(a.options ? { options: knownOptions(a.options) } : {}),
        responseCapability: "live",
        supportsFeedback: false,
      });
    } else if (r.kind === "question") {
      const q = item && isKnownTurnItem(item) && item.type === "user_input_request" ? item : null;
      if (!q) {
        notLoaded(requestId, createdAt, "Question", r.summary);
        continue;
      }
      userInputs.push({
        requestId,
        createdAt,
        questions: q.questions.map(question),
        responseCapability: "live",
        dismissible: true,
      });
    } else if (r.kind === "decision") {
      const options = r.options ?? [];
      const requiredProfile =
        typeof r.requiredProfile === "string" && r.requiredProfile.trim().length > 0
          ? r.requiredProfile.trim()
          : null;
      if (requiredProfile) {
        decisionRequiredProfiles.set(r.requestId, requiredProfile);
      }
      decisionOptionIds.set(r.requestId, new Map(options.map((o) => [o.id, o.id])));
      userInputs.push({
        requestId,
        createdAt,
        questions: [
          question({
            id: DECISION_QUESTION_ID,
            header: requiredProfile ? `Decision · ${requiredProfile}` : "Decision",
            question: r.context ? `${r.summary}\n\n${r.context}` : r.summary,
            // The option id is the answer (v1 option value), so two options with one label stay apart.
            options: options.map((o) => ({
              label: o.label,
              value: o.id,
              description: o.id === r.recommended ? `${o.consequence} (Recommended)` : o.consequence,
            })),
            allowCustomAnswer: false,
          }),
        ],
        responseCapability: "live",
        dismissible: true,
      });
    } else if (r.kind === "resend") {
      // GOAT 2's own ask (no v1 counterpart): a message whose delivery is unknown after a restart. It docks as a
      // choice-only question, Resend or Drop, answered with outcome resend / dropped.
      resendRequests.add(r.requestId);
      userInputs.push({
        requestId,
        createdAt,
        questions: [
          question({
            id: RESEND_QUESTION_ID,
            header: "Message not confirmed",
            question: r.summary,
            options: [
              { label: RESEND_LABEL, description: "Send the message again" },
              { label: DROP_LABEL, description: "Leave it unsent" },
            ],
            allowCustomAnswer: false,
          }),
        ],
        responseCapability: "live",
        dismissible: false,
      });
    } else if (r.kind === "signin") {
      signinRequests.add(r.requestId);
      userInputs.push({
        requestId,
        createdAt,
        questions: [
          question({
            id: SIGNIN_QUESTION_ID,
            header: "Sign-in needed",
            question: r.context ? `${r.summary}\n\n${r.context}` : r.summary,
            options: [
              { label: SIGNIN_ACCEPT_LABEL, description: "Confirm sign-in and resume" },
              { label: SIGNIN_CANCEL_LABEL, description: "Cancel this sign-in request" },
            ],
            allowCustomAnswer: false,
          }),
        ],
        responseCapability: "live",
        dismissible: true,
      });
    } else {
      // A request kind from a newer host: shown with its summary, can only be dismissed (cancel), never answered.
      notLoaded(requestId, createdAt, "Request", r.summary);
    }
  }
  return {
    approvals,
    userInputs,
    decisionOptionIds,
    decisionRequiredProfiles,
    resendRequests,
    signinRequests,
    unloaded,
  };
}

export type Goat2Resolve =
  | { readonly outcome: "answered"; readonly answers: Record<string, string | string[]> }
  | { readonly outcome: "decided"; readonly optionId: string }
  | { readonly outcome: "resend" | "dropped" }
  | { readonly outcome: "accept" | "cancel" };

/** The resolve_request body for v1's built answers (buildPendingUserInputAnswers), or null if a decision's choice is unknown. */
export function resolveBody(
  requestId: string,
  answers: Record<string, unknown>,
  dock: Goat2DockRequests,
): Goat2Resolve | null {
  if (dock.unloaded.has(requestId)) return null;
  if (dock.signinRequests.has(requestId)) {
    // Sign-in requests never carry answers in resolve_request (actor.rs writes answers to the thread log
    // and passes answers: None to the engine). Only explicit accept/cancel confirmation is permitted.
    const chosen = answers[SIGNIN_QUESTION_ID];
    if (chosen === SIGNIN_ACCEPT_LABEL) return { outcome: "accept" };
    if (chosen === SIGNIN_CANCEL_LABEL) return { outcome: "cancel" };
    return null;
  }
  if (dock.resendRequests.has(requestId)) {
    const chosen = answers[RESEND_QUESTION_ID];
    return chosen === RESEND_LABEL ? { outcome: "resend" } : chosen === DROP_LABEL ? { outcome: "dropped" } : null;
  }
  const decision = dock.decisionOptionIds.get(requestId);
  if (decision) {
    const chosen = answers[DECISION_QUESTION_ID];
    const optionId = typeof chosen === "string" ? decision.get(chosen) : undefined;
    return optionId ? { outcome: "decided", optionId } : null;
  }
  const out: Record<string, string | string[]> = {};
  for (const [k, v] of Object.entries(answers)) {
    if (typeof v === "string" || (Array.isArray(v) && v.every((x) => typeof x === "string"))) {
      out[k] = v as string | string[];
    }
  }
  return { outcome: "answered", answers: out };
}
