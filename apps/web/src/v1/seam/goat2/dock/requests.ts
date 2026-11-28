// GOAT 2 seam (lane F, needs-you dock, structure/70_needs_you_dock.md): GOAT 2's open requests -> v1's pending
// approvals and questions, the shapes v1's composer panels read (ComposerPendingApprovalPanel / Actions,
// ComposerPendingUserInputPanel). Oldest first, as v1 shows them (approvals before questions is the dock's choice).
// - approval: request.opened kind approval + its approval_request item (kind, prompt, reason, the engine's options).
// - question: kind question + its user_input_request item (v1's question shape, copied from v1 in the contracts).
// - decision (bot): a one-question, choice-only user input; each option's consequence is its description and the
//   recommended one is marked, as the dock guide fixes. Answers go back as decided + optionId.
// Every request is "live" and dismissible: the host closes requests an engine can no longer answer, and every
// question / decision accepts cancel (P2-E). Feedback on decline does not reach engines yet: supportsFeedback false.
import { RuntimeRequestId, type ProviderApprovalOption, type ProviderRequestKind } from "@goat/contracts";
import type { ThreadPendingApproval, ThreadPendingUserInput, ThreadUserInputQuestion } from "@goat/client-runtime/state/thread-requests";
import type { RequestOpened, TurnItem } from "../../../../host/wire.ts";

export type Goat2OpenRequest = RequestOpened & { readonly at?: string };

export interface Goat2DockRequests {
  readonly approvals: ReadonlyArray<ThreadPendingApproval>;
  readonly userInputs: ReadonlyArray<ThreadPendingUserInput>;
  /** Bot decisions: request id -> option label -> option id. */
  readonly decisionOptionIds: ReadonlyMap<string, ReadonlyMap<string, string>>;
  /** GOAT 2 resend asks (answered resend / dropped). */
  readonly resendRequests: ReadonlySet<string>;
}

export const DECISION_QUESTION_ID = "decision";
export const RESEND_QUESTION_ID = "resend";
const RESEND_LABEL = "Resend";
const DROP_LABEL = "Drop";

function question(q: {
  id: string; header: string; question: string;
  options: ReadonlyArray<{ label: string; description: string; value?: string; preview?: string }>;
  multiSelect?: boolean; allowCustomAnswer?: boolean; initialAnswer?: string; required?: boolean;
}): ThreadUserInputQuestion {
  return { ...q, options: q.options.map((o) => ({ ...o })), multiSelect: q.multiSelect ?? false } as ThreadUserInputQuestion;
}

export function dockRequests(open: ReadonlyArray<Goat2OpenRequest>, items: Readonly<Record<string, TurnItem>>): Goat2DockRequests {
  const approvals: ThreadPendingApproval[] = [];
  const userInputs: ThreadPendingUserInput[] = [];
  const decisionOptionIds = new Map<string, ReadonlyMap<string, string>>();
  const resendRequests = new Set<string>();
  for (const r of open) {
    const requestId = RuntimeRequestId.make(r.requestId);
    const createdAt = r.at ?? "";
    const item = items[r.requestId];
    if (r.kind === "approval") {
      const a = item?.type === "approval_request" ? item : null;
      approvals.push({
        requestId,
        requestKind: (a?.requestKind ?? "permission") as ProviderRequestKind,
        createdAt,
        detail: a?.prompt ?? r.summary,
        ...(a?.reason ? { reason: a.reason } : {}),
        ...(a?.options ? { options: a.options as ReadonlyArray<ProviderApprovalOption> } : {}),
        responseCapability: "live",
        supportsFeedback: false,
      });
    } else if (r.kind === "question") {
      const q = item?.type === "user_input_request" ? item : null;
      userInputs.push({
        requestId,
        createdAt,
        // A question whose item is not loaded yet still docks with its summary as a free-text question.
        questions: q ? q.questions.map(question) : [question({ id: "answer", header: "Question", question: r.summary, options: [], allowCustomAnswer: true })],
        responseCapability: "live",
        dismissible: true,
      });
    } else if (r.kind === "decision") {
      const options = r.options ?? [];
      decisionOptionIds.set(r.requestId, new Map(options.map((o) => [o.label, o.id])));
      userInputs.push({
        requestId,
        createdAt,
        questions: [question({
          id: DECISION_QUESTION_ID,
          header: "Decision",
          question: r.context ? `${r.summary}\n\n${r.context}` : r.summary,
          options: options.map((o) => ({ label: o.label, description: o.id === r.recommended ? `${o.consequence} (Recommended)` : o.consequence })),
          allowCustomAnswer: false,
        })],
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
        questions: [question({ id: RESEND_QUESTION_ID, header: "Message not confirmed", question: r.summary,
          options: [{ label: RESEND_LABEL, description: "Send the message again" }, { label: DROP_LABEL, description: "Leave it unsent" }], allowCustomAnswer: false })],
        responseCapability: "live",
        dismissible: false,
      });
    } else if (r.kind === "signin") {
      // Until the sign-in dock (v1 SecretRequestCard over provider_auth_respond) lands, a sign-in ask docks with its
      // summary and can only be dismissed; it is never hidden.
      userInputs.push({
        requestId,
        createdAt,
        questions: [question({ id: "signin", header: "Sign-in needed", question: r.summary, options: [], allowCustomAnswer: false })],
        responseCapability: "live",
        dismissible: true,
      });
    }
  }
  return { approvals, userInputs, decisionOptionIds, resendRequests };
}

export type Goat2Resolve =
  | { readonly outcome: "answered"; readonly answers: Record<string, string | string[]> }
  | { readonly outcome: "decided"; readonly optionId: string }
  | { readonly outcome: "resend" | "dropped" };

/** The resolve_request body for v1's built answers (buildPendingUserInputAnswers), or null if a decision's choice is unknown. */
export function resolveBody(requestId: string, answers: Record<string, unknown>, dock: Goat2DockRequests): Goat2Resolve | null {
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
    if (typeof v === "string" || (Array.isArray(v) && v.every((x) => typeof x === "string"))) out[k] = v as string | string[];
  }
  return { outcome: "answered", answers: out };
}
