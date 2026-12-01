// Lane F seam tests (needs-you dock, structure/70): GOAT 2 open requests -> v1 pending shapes, and v1's own answer
// helpers -> resolve_request bodies.
import { describe, expect, it } from "vitest";
import { item } from "../../../../host/fakeHost.ts";
import { buildPendingUserInputAnswers, togglePendingUserInputOptionSelection, setPendingUserInputCustomAnswer } from "@goat/client-runtime/state/user-input-draft";
import { dockRequests, resolveBody, DECISION_QUESTION_ID, RESEND_QUESTION_ID } from "./requests.ts";

const T = "2026-11-28T01:00:00.000Z";
const approvalItem = item("t", "r1", "it-a", T, { type: "approval_request", requestId: "req-a", requestKind: "command", prompt: "pnpm -r typecheck", reason: "Runs the checks.",
  options: [{ decision: "accept", label: "Approve" }, { decision: "acceptForSession", label: "Always allow this session" }, { decision: "decline", label: "Decline" }] });
const questionItem = item("t", "r1", "it-q", T, { type: "user_input_request", requestId: "req-q", questions: [
  { id: "release", header: "Release", question: "Which release?", options: [{ label: "v2.93.0", description: "Ships tomorrow" }, { label: "Hold", description: "Wait" }] },
  { id: "notes", header: "Notes", question: "Anything else?", options: [], allowCustomAnswer: true },
] });

describe("dockRequests", () => {
  const open = [
    { requestId: "req-q", runId: "r1", itemId: "it-q", kind: "question" as const, summary: "Which release?", at: T },
    { requestId: "req-a", runId: "r1", itemId: "it-a", kind: "approval" as const, summary: "Run checks?", at: T },
    { requestId: "ask_1", runId: null, itemId: null, kind: "decision" as const, summary: "Merge PR #7712?", context: "CI is green.", recommended: "merge",
      options: [{ id: "merge", label: "Merge", consequence: "Lands now" }, { id: "fix", label: "Fix first", consequence: "Reviewer fixes nits" }, { id: "later", label: "Not now", consequence: "Stays open" }] },
  ];
  const dock = dockRequests(open, { "req-a": approvalItem, "req-q": questionItem });

  it("maps an approval with the engine's kind, prompt, reason and options; live; no feedback", () => {
    expect(dock.approvals).toHaveLength(1);
    expect(dock.approvals[0]).toMatchObject({ requestId: "req-a", requestKind: "command", detail: "pnpm -r typecheck", reason: "Runs the checks.", responseCapability: "live", supportsFeedback: false });
    expect(dock.approvals[0]!.options!.map((o) => o.decision)).toEqual(["accept", "acceptForSession", "decline"]);
  });

  it("maps questions and a bot decision as dismissible user inputs, oldest first", () => {
    expect(dock.userInputs.map((u) => u.requestId)).toEqual(["req-q", "ask_1"]);
    expect(dock.userInputs.every((u) => u.dismissible && u.responseCapability === "live")).toBe(true);
    const decision = dock.userInputs[1]!.questions[0]!;
    expect(decision).toMatchObject({ id: DECISION_QUESTION_ID, question: "Merge PR #7712?\n\nCI is green.", multiSelect: false, allowCustomAnswer: false });
    expect(decision.options.map((o) => o.description)).toEqual(["Lands now (Recommended)", "Reviewer fixes nits", "Stays open"]);
  });

  it("answers a question through v1's helpers: an option label and free text", () => {
    const [release, notes] = dock.userInputs[0]!.questions;
    const drafts = {
      release: togglePendingUserInputOptionSelection(release!, undefined, "Hold"),
      notes: setPendingUserInputCustomAnswer(undefined, "Ship after the freeze"),
    };
    const answers = buildPendingUserInputAnswers(dock.userInputs[0]!.questions, drafts);
    expect(resolveBody("req-q", answers!, dock)).toEqual({ outcome: "answered", answers: { release: "Hold", notes: "Ship after the freeze" } });
  });

  it("answers a decision with decided + the chosen option's id", () => {
    const q = dock.userInputs[1]!.questions[0]!;
    // The panel toggles an option by its value, which is the decision option's id.
    const answers = buildPendingUserInputAnswers([q], { [q.id]: togglePendingUserInputOptionSelection(q, undefined, "fix") });
    expect(resolveBody("ask_1", answers!, dock)).toEqual({ outcome: "decided", optionId: "fix" });
    expect(resolveBody("ask_1", { [DECISION_QUESTION_ID]: "Something else" }, dock)).toBeNull();
  });

  it("keeps two decision options with the same label apart", () => {
    const d = dockRequests([{ requestId: "ask_2", runId: null, itemId: null, kind: "decision", summary: "Which?",
      options: [{ id: "a", label: "Same", consequence: "first" }, { id: "b", label: "Same", consequence: "second" }] }], {});
    const q = d.userInputs[0]!.questions[0]!;
    const answers = buildPendingUserInputAnswers([q], { [q.id]: togglePendingUserInputOptionSelection(q, undefined, "b") });
    expect(resolveBody("ask_2", answers!, d)).toEqual({ outcome: "decided", optionId: "b" });
  });

  it("offers only approval decisions this client knows; only newer ones leave a dismiss", () => {
    const mixed = item("t", "r1", "it-m", T, { type: "approval_request", requestId: "req-m", requestKind: "command", prompt: "ls",
      options: [{ decision: "acceptOnce", label: "Once" }, { decision: "accept", label: "Approve" }, { decision: "decline", label: "Decline" }] });
    const newer = item("t", "r1", "it-n", T, { type: "approval_request", requestId: "req-n", requestKind: "command", prompt: "ls",
      options: [{ decision: "acceptOnce", label: "Once" }] });
    const d = dockRequests([
      { requestId: "req-m", runId: "r1", itemId: "it-m", kind: "approval", summary: "Run?", at: T },
      { requestId: "req-n", runId: "r1", itemId: "it-n", kind: "approval", summary: "Run?", at: T },
    ], { "req-m": mixed, "req-n": newer });
    expect(d.approvals.map((a) => a.options!.map((o) => o.decision))).toEqual([["accept", "decline"], ["cancel"]]);
  });

  it("docks a request of a newer kind as dismiss-only", () => {
    const d = dockRequests([{ requestId: "req-z", runId: null, itemId: null, kind: "future_kind", summary: "Something new", at: T }], {});
    expect(d.userInputs.map((u) => [u.requestId, u.responseCapability, u.dismissible, u.questions[0]!.question])).toEqual([["req-z", "not_resumable", true, "Something new"]]);
    expect(resolveBody("req-z", { anything: "x" }, d)).toBeNull();
  });

  it("uses a runless request's own item (RequestOpened.item)", () => {
    const own = item("t", "", "it-own", T, { type: "user_input_request", requestId: "req-own", questions: [
      { id: "branch", header: "Branch", question: "Pick a branch", options: [{ label: "main", description: "" }, { label: "release", description: "" }] }] });
    const d = dockRequests([{ requestId: "req-own", runId: null, itemId: null, kind: "question", summary: "Pick a branch", item: own }], {});
    expect(d.userInputs[0]!.questions.map((q) => q.id)).toEqual(["branch"]);
    expect(d.unloaded.size).toBe(0);
  });

  it("fails closed when a request's item is not loaded: shown, dismissible, never answered", () => {
    const d = dockRequests([
      { requestId: "req-x", runId: "r1", itemId: "it-x", kind: "approval", summary: "Run it?", at: T },
      { requestId: "req-y", runId: "r1", itemId: "it-y", kind: "question", summary: "Which one?", at: T },
    ], {});
    expect(d.approvals).toEqual([]);
    expect(d.userInputs.map((u) => [u.requestId, u.responseCapability, u.dismissible, u.questions[0]!.question])).toEqual([
      ["req-x", "not_resumable", true, "Run it?"], ["req-y", "not_resumable", true, "Which one?"],
    ]);
    expect(resolveBody("req-y", { anything: "x" }, d)).toBeNull();
  });

  it("docks a resend ask as Resend / Drop and a sign-in ask as a dismissible line", () => {
    const d = dockRequests([
      { requestId: "resend:r1", runId: "r1", itemId: null, kind: "resend", summary: "Your message may not have reached the agent.", at: T },
      { requestId: "signin:codex", runId: null, itemId: null, kind: "signin", summary: "Sign in to Codex", at: T },
    ], {});
    expect(d.userInputs.map((u) => [u.requestId, u.dismissible, u.questions[0]!.options.map((o) => o.label)])).toEqual([
      ["resend:r1", false, ["Resend", "Drop"]], ["signin:codex", true, []],
    ]);
    expect(resolveBody("resend:r1", { [RESEND_QUESTION_ID]: "Resend" }, d)).toEqual({ outcome: "resend" });
    expect(resolveBody("resend:r1", { [RESEND_QUESTION_ID]: "Drop" }, d)).toEqual({ outcome: "dropped" });
  });

  it("strips acceptForSession and acceptAlways for codeCellApproval requests", () => {
    const meta = {
      cellId: "cell-42",
      lineageId: "lin-7",
      blockedStep: 2,
      blockedPath: "worktree.remove",
      blockedLine: 4,
      blockedArgsSummary: '{"worktreePath":"/repo/.wt/feature"}',
      scriptBlobId: "blob-abc-123",
    };
    const withAllOptions = item("t", "r1", "it-cc-1", T, {
      type: "approval_request",
      requestId: "req-cc-1",
      requestKind: "permission",
      prompt: "worktree.remove",
      options: [
        { decision: "accept", label: "Approve" },
        { decision: "acceptForSession", label: "Always allow this session" },
        { decision: "acceptAlways", label: "Always allow" },
        { decision: "decline", label: "Decline" },
        { decision: "cancel", label: "Cancel" },
      ],
    });
    const withoutOptions = item("t", "r1", "it-cc-2", T, {
      type: "approval_request",
      requestId: "req-cc-2",
      requestKind: "permission",
      prompt: "project.delete",
    });

    const d = dockRequests(
      [
        { requestId: "req-cc-1", runId: "r1", itemId: "it-cc-1", kind: "approval", summary: "Approve worktree.remove?", at: T, codeCellApproval: meta },
        { requestId: "req-cc-2", runId: "r1", itemId: "it-cc-2", kind: "approval", summary: "Approve project.delete?", at: T, codeCellApproval: meta },
      ],
      { "req-cc-1": withAllOptions, "req-cc-2": withoutOptions },
    );

    expect(d.approvals).toHaveLength(2);
    expect(d.approvals[0]!.options!.map((o) => o.decision)).toEqual(["accept", "decline", "cancel"]);
    expect(d.approvals[1]!.options!.map((o) => o.decision)).toEqual(["cancel", "decline", "accept"]);
    expect(d.codeCellApprovals.get("req-cc-1")).toEqual(meta);
    expect(d.codeCellApprovals.get("req-cc-2")).toEqual(meta);
  });
});
