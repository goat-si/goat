// GOAT 2 seam (lane F, needs-you dock, structure/70_needs_you_dock.md): GOAT 2's open requests -> v1's pending
// approvals and questions, the shapes v1's composer panels read (ComposerPendingApprovalPanel / Actions,
// ComposerPendingUserInputPanel). Oldest first, as v1 shows them (approvals before questions is the dock's choice).
// - approval: request.opened kind approval + its approval_request item (kind, prompt, reason, the engine's options).
// - question: kind question + its user_input_request item (v1's question shape, copied from v1 in the contracts).
// - decision (bot): a one-question, choice-only user input; each option's consequence is its description and the
//   recommended one is marked, as the dock guide fixes. Answers go back as decided + optionId.
// Every request is "live" and dismissible: the host closes requests an engine can no longer answer, and every
// question / decision accepts cancel (P2-E). Feedback on decline does not reach engines yet: supportsFeedback false.
// The waiting item is the request's own (a runless engine ask carries it on request.opened) or the item.completed line
// it names. A request whose item is not loaded yet (an older page) fails closed: it docks with its summary, can only be
// dismissed, and no answer is built for it (unloaded); the dock loads older pages to find the item.
import { RuntimeRequestId, type ProviderApprovalOption, type ProviderRequestKind } from "@goat/contracts";
import { isKnownTurnItem, type CodeCellApprovalMeta } from "@goat2/contracts-rs";
import type { ThreadPendingApproval, ThreadPendingUserInput, ThreadUserInputQuestion } from "@goat/client-runtime/state/thread-requests";
import type { RequestOpened, TurnItem } from "../../../../host/wire.ts";

export type Goat2OpenRequest = RequestOpened & { readonly at?: string };

export interface Goat2DockRequests {
  readonly approvals: ReadonlyArray<ThreadPendingApproval>;
  readonly userInputs: ReadonlyArray<ThreadPendingUserInput>;
  /** Bot decisions: request id -> the option ids offered (each option's v1 value is its id). */
  readonly decisionOptionIds: ReadonlyMap<string, ReadonlyMap<string, string>>;
  /** Code Mode (`goat_run`) approval metadata: request id -> blocked call / script blob context. */
  readonly codeCellApprovals: ReadonlyMap<string, CodeCellApprovalMeta>;
  /** GOAT 2 resend asks (answered resend / dropped). */
  readonly resendRequests: ReadonlySet<string>;
  /** Requests whose waiting item is not loaded: shown, dismissible, never answered. */
  readonly unloaded: ReadonlySet<string>;
}

export const DECISION_QUESTION_ID = "decision";
/** Approval decisions this client can send (contracts RequestOutcomeKnown); an engine may offer newer ones. */
export const KNOWN_APPROVAL_DECISIONS: ReadonlySet<string> = new Set(["accept", "acceptForSession", "acceptAlways", "decline", "cancel"]);
/** Code Mode (`goat_run`) approvals allow single-call decisions only (D-2026-12-01-R §9.5 #3). */
export const SINGLE_CALL_APPROVAL_DECISIONS: ReadonlySet<string> = new Set(["accept", "decline", "cancel"]);
const DEFAULT_SINGLE_CALL_APPROVAL_OPTIONS: ReadonlyArray<ProviderApprovalOption> = [
  { decision: "cancel", label: "Cancel" },
  { decision: "decline", label: "Decline" },
  { decision: "accept", label: "Approve" },
];
export const RESEND_QUESTION_ID = "resend";
const RESEND_LABEL = "Resend";
const DROP_LABEL = "Drop";

function knownOptions(
  options: ReadonlyArray<{ readonly decision: string; readonly label: string }>,
  allowed: ReadonlySet<string> = KNOWN_APPROVAL_DECISIONS,
): ReadonlyArray<ProviderApprovalOption> {
  const known = options.filter((o) => allowed.has(o.decision)) as unknown as ReadonlyArray<ProviderApprovalOption>;
  return known.length > 0 ? known : [{ decision: "cancel", label: "Dismiss" }];
}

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
  const codeCellApprovals = new Map<string, CodeCellApprovalMeta>();
  const resendRequests = new Set<string>();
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
      if (!a) { notLoaded(requestId, createdAt, "Approval", r.summary); continue; }
      const codeCellMeta = r.codeCellApproval;
      if (codeCellMeta) {
        codeCellApprovals.set(r.requestId, codeCellMeta);
      }
      const options = a.options
        ? knownOptions(a.options, codeCellMeta ? SINGLE_CALL_APPROVAL_DECISIONS : KNOWN_APPROVAL_DECISIONS)
        : codeCellMeta
          ? DEFAULT_SINGLE_CALL_APPROVAL_OPTIONS
          : undefined;
      approvals.push({
        requestId,
        requestKind: a.requestKind as ProviderRequestKind,
        createdAt,
        ...(a.prompt !== undefined ? { detail: a.prompt } : {}),
        ...(a.reason ? { reason: a.reason } : {}),
        // Only decisions this client knows are offered: a newer one is never sent. If the engine offered only newer
        // ones, the person can still dismiss (cancel), never approve something the engine did not offer.
        // Code Mode (`goat_run`) approvals strip session/always decisions so approval applies to 1 call only.
        ...(options ? { options } : {}),
        responseCapability: "live",
        supportsFeedback: false,
      });
    } else if (r.kind === "question") {
      const q = item && isKnownTurnItem(item) && item.type === "user_input_request" ? item : null;
      if (!q) { notLoaded(requestId, createdAt, "Question", r.summary); continue; }
      userInputs.push({
        requestId,
        createdAt,
        questions: q.questions.map(question),
        responseCapability: "live",
        dismissible: true,
      });
    } else if (r.kind === "decision") {
      const options = r.options ?? [];
      decisionOptionIds.set(r.requestId, new Map(options.map((o) => [o.id, o.id])));
      userInputs.push({
        requestId,
        createdAt,
        questions: [question({
          id: DECISION_QUESTION_ID,
          header: "Decision",
          question: r.context ? `${r.summary}\n\n${r.context}` : r.summary,
          // The option id is the answer (v1 option value), so two options with one label stay apart.
          options: options.map((o) => ({ label: o.label, value: o.id, description: o.id === r.recommended ? `${o.consequence} (Recommended)` : o.consequence })),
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
    } else {
      // A request kind from a newer host: shown with its summary, can only be dismissed (cancel), never answered.
      notLoaded(requestId, createdAt, "Request", r.summary);
    }
  }
  return { approvals, userInputs, decisionOptionIds, codeCellApprovals, resendRequests, unloaded };
}

export type Goat2Resolve =
  | { readonly outcome: "answered"; readonly answers: Record<string, string | string[]> }
  | { readonly outcome: "decided"; readonly optionId: string }
  | { readonly outcome: "resend" | "dropped" };

/** The resolve_request body for v1's built answers (buildPendingUserInputAnswers), or null if a decision's choice is unknown. */
export function resolveBody(requestId: string, answers: Record<string, unknown>, dock: Goat2DockRequests): Goat2Resolve | null {
  if (dock.unloaded.has(requestId)) return null;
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
