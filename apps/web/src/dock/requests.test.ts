import { describe, expect, it } from "vitest";
import { item, line } from "../host/fakeHost.ts";
import { apply, deriveThread, emptyState, emptyThread, type HostState } from "../host/store.ts";
import {
  buildPendingUserInputAnswers,
  togglePendingUserInputOptionSelection,
  setPendingUserInputCustomAnswer,
} from "@goat2/client/user-input-draft";
import {
  dockRequests,
  resolveBody,
  DECISION_QUESTION_ID,
  HANDOFF_QUESTION_ID,
  RESEND_QUESTION_ID,
  SECRET_QUESTION_ID,
  SIGNIN_QUESTION_ID,
  type Goat2OpenRequest,
} from "./requests.ts";
import { webT } from "../i18n/index.ts";

const T = "2026-11-28T01:00:00.000Z";

const req = (
  requestId: string,
  kind: Goat2OpenRequest["kind"],
  summary: string,
  extra: Partial<Goat2OpenRequest> = {},
): Goat2OpenRequest => ({ requestId, runId: null, itemId: null, kind, summary, at: T, ...extra });

const approvalReqItem = (
  requestId: string,
  itemId: string,
  requestKind: string,
  prompt: string,
  options?: Array<{ decision: string; label: string }>,
  extra: Record<string, unknown> = {},
) => item("t", "r1", itemId, T, { type: "approval_request", requestId, requestKind, prompt, ...(options !== undefined ? { options } : {}), ...extra });

function replayAndDerive(events: ReadonlyArray<ReturnType<typeof line>>) {
  let state: HostState = { ...emptyState(), threads: { t: emptyThread("t", "s1") } };
  for (const event of events) {
    state = apply(state, { type: "thread_event", subId: "s1", threadId: "t", line: event }).state;
  }
  const derived = deriveThread(state.threads.t);
  return { derived, dock: dockRequests(derived.openRequests, derived.requestItems) };
}

const approvalItem = approvalReqItem(
  "req-a",
  "it-a",
  "command",
  "pnpm -r typecheck",
  [
    { decision: "accept", label: "Approve" },
    { decision: "acceptForSession", label: "Always allow this session" },
    { decision: "decline", label: "Decline" },
  ],
  { reason: "Runs the checks." },
);

const questionItem = item("t", "r1", "it-q", T, {
  type: "user_input_request",
  requestId: "req-q",
  questions: [
    {
      id: "release",
      header: "Release",
      question: "Which release?",
      options: [
        { label: "v2.93.0", description: "Ships tomorrow" },
        { label: "Hold", description: "Wait" },
      ],
    },
    { id: "notes", header: "Notes", question: "Anything else?", options: [], allowCustomAnswer: true },
  ],
});

describe("dockRequests", () => {
  it("does not dock usage-limit recovery as a question", () => {
    const result = dockRequests([req("usage_limit:1:r1", "usage_limit", "Rate limited")], {});
    expect(result.userInputs).toEqual([]);
    expect(result.approvals).toEqual([]);
    expect(result.unloaded.size).toBe(0);
  });

  it("loads a runless goat_ask question by its item and request identities", () => {
    const waiting = item("t", "r1", "item_req_ask", T, {
      type: "user_input_request",
      requestId: "req_ask",
      questions: [{ id: "release", header: "Release", question: "Which release?", options: [{ label: "Hold", description: "Wait" }] }],
    });
    const { dock } = replayAndDerive([
      line(1, T, { type: "item.completed", runId: "r1", engineLocator: null, item: waiting }),
      line(2, T, { type: "request.opened", requestId: "req_ask", runId: null, itemId: "item_req_ask", kind: "question", summary: "Which release?" }),
    ]);
    expect(dock.userInputs[0]?.questions[0]?.options.map((o) => o.label)).toEqual(["Hold"]);
    expect(dock.unloaded.has("req_ask")).toBe(false);
  });

  it("does not match a runless request to an item belonging to a different request", () => {
    const waiting = item("t", "r1", "item_req_ask", T, {
      type: "user_input_request",
      requestId: "other",
      questions: [{ id: "release", header: "Release", question: "Which release?", options: [{ label: "Hold", description: "Wait" }] }],
    });
    const { dock } = replayAndDerive([
      line(1, T, { type: "item.completed", runId: "r1", engineLocator: null, item: waiting }),
      line(2, T, { type: "request.opened", requestId: "req_ask", runId: null, itemId: "item_req_ask", kind: "question", summary: "Which release?" }),
    ]);
    expect(dock.unloaded.has("req_ask")).toBe(true);
  });

  it("leaves an ambiguous runless request unloaded", () => {
    const question = {
      type: "user_input_request" as const,
      requestId: "req_ask",
      questions: [{ id: "q", header: "Question", question: "Choose?", options: [{ label: "Hold", description: "Wait" }] }],
    };
    const { dock } = replayAndDerive([
      line(1, T, { type: "item.completed", runId: "r1", engineLocator: null, item: item("t", "r1", "same", T, question) }),
      line(2, T, { type: "item.completed", runId: "r2", engineLocator: null, item: item("t", "r2", "same", T, question) }),
      line(3, T, { type: "request.opened", requestId: "req_ask", runId: null, itemId: "same", kind: "question", summary: "Choose?" }),
    ]);
    expect(dock.unloaded.has("req_ask")).toBe(true);
  });

  it("renders a host request using its referenced engine item despite different request IDs", () => {
    const approval = approvalReqItem("codex:1:0", "item-1", "command", "echo hello", [
      { decision: "accept", label: "Approve" },
      { decision: "decline", label: "Decline" },
    ]);
    const { dock } = replayAndDerive([
      line(1, T, { type: "item.completed", runId: "r1", engineLocator: null, item: approval }),
      line(2, T, { type: "request.opened", requestId: "req_host", runId: "r1", itemId: "item-1", kind: "approval", summary: "Run command?" }),
    ]);
    expect(dock.approvals[0]?.requestId).toBe("req_host");
    expect(dock.approvals[0]?.options?.map((o) => o.label)).toEqual(["Approve", "Decline"]);
    expect(dock.unloaded.has("req_host")).toBe(false);
  });

  it("correlates questions by run and item, including when an engine reuses an item ID", () => {
    const old = item("t", "old", "same", T, { type: "user_input_request", requestId: "old-native", questions: [{ id: "old", header: "Old", question: "Old?", options: [] }] });
    const current = item("t", "new", "same", T, {
      type: "user_input_request",
      requestId: "native:1",
      questions: [{ id: "q", header: "New", question: "Choose?", options: [{ label: "Yes", description: "Proceed" }], allowCustomAnswer: true }],
    });
    const { derived, dock } = replayAndDerive([
      line(1, T, { type: "item.completed", runId: "new", engineLocator: null, item: current }),
      line(2, T, { type: "item.completed", runId: "old", engineLocator: null, item: old }),
      line(3, T, { type: "request.opened", requestId: "req_question", runId: "new", itemId: "same", kind: "question", summary: "Choose?" }),
    ]);
    expect(dock.userInputs[0]).toMatchObject({ requestId: "req_question", questions: [{ id: "q", question: "Choose?", allowCustomAnswer: true }] });
    expect(dock.unloaded.has("req_question")).toBe(false);
    expect(dockRequests([req("req_other", "question", "Choose?", { runId: "other", itemId: "same" })], derived.requestItems).unloaded.has("req_other")).toBe(true);
  });

  it.each(["command", "file-change", "mcp-elicitation"] as const)("projects a mismatched %s approval under the host ID", (requestKind) => {
    const waiting = approvalReqItem("provider:1", "item-1", requestKind, "Approve?", [
      { decision: "accept", label: "Approve" },
      { decision: "decline", label: "Decline" },
    ]);
    const { dock } = replayAndDerive([
      line(1, T, { type: "item.completed", runId: "r1", engineLocator: null, item: waiting }),
      line(2, T, { type: "request.opened", requestId: "req_host", runId: "r1", itemId: "item-1", kind: "approval", summary: "Approve?" }),
    ]);
    expect(dock.approvals[0]).toMatchObject({ requestId: "req_host", requestKind, options: [{ decision: "accept" }, { decision: "decline" }] });
    expect(dock.unloaded.has("req_host")).toBe(false);
  });

  const open = [
    req("req-q", "question", "Which release?", { runId: "r1", itemId: "it-q" }),
    req("req-a", "approval", "Run checks?", { runId: "r1", itemId: "it-a" }),
    req("ask_1", "decision", "Merge PR #7712?", {
      context: "CI is green.",
      recommended: "merge",
      options: [
        { id: "merge", label: "Merge", consequence: "Lands now" },
        { id: "fix", label: "Fix first", consequence: "Reviewer fixes nits" },
        { id: "later", label: "Not now", consequence: "Stays open" },
      ],
    }),
  ];
  const dock = dockRequests(open, { "req-a": approvalItem, "req-q": questionItem });

  it("maps an approval with the engine's kind, prompt, reason and options; live; no feedback", () => {
    expect(dock.approvals).toHaveLength(1);
    expect(dock.approvals[0]).toMatchObject({
      requestId: "req-a",
      requestKind: "command",
      detail: "pnpm -r typecheck",
      reason: "Runs the checks.",
      responseCapability: "live",
      supportsFeedback: false,
    });
    expect(dock.approvals[0]!.options!.map((o) => o.decision)).toEqual(["accept", "acceptForSession", "decline"]);
    expect(dock.computerUseApprovals.size).toBe(0);
    expect(dock.computerUsePermissions).toHaveLength(0);
  });

  it("maps questions and a bot decision as dismissible user inputs, oldest first", () => {
    expect(dock.userInputs.map((u) => u.requestId)).toEqual(["req-q", "ask_1"]);
    expect(dock.userInputs.every((u) => u.dismissible && u.responseCapability === "live")).toBe(true);
    const decision = dock.userInputs[1]!.questions[0]!;
    expect(decision).toMatchObject({
      id: DECISION_QUESTION_ID,
      header: "Decision",
      question: "Merge PR #7712?\n\nCI is green.",
      multiSelect: false,
      allowCustomAnswer: false,
    });
    expect(decision.options.map((o) => o.description)).toEqual(["Lands now (Recommended)", "Reviewer fixes nits", "Stays open"]);
  });

  it("exposes recovered message mode while keeping the question dismissible", () => {
    const result = dockRequests([{ ...open[0]!, responseMode: "message", resumedAfterRestart: true }], { "req-q": questionItem });
    expect(result.userInputs[0]).toMatchObject({ responseMode: "message", responseCapability: "live", resumedAfterRestart: true, dismissible: true });
    expect(resolveBody("req-q", { release: "Hold" }, result)).toEqual({ outcome: "answered", answers: { release: "Hold" } });
  });

  it("projects a recovered mismatched-ID question with its restart fields", () => {
    const questions = [{ id: "release", header: "Release", question: "Which release?", options: [{ label: "Hold", description: "Wait" }] }];
    const waiting = item("t", "r1", "it-q", T, { type: "user_input_request", requestId: "provider:1", questions });
    const request = { requestId: "req-q", runId: "r1", itemId: "it-q", kind: "question" as const, summary: "Which release?", restartQuestions: questions };
    const { derived, dock: d } = replayAndDerive([
      line(1, T, { type: "item.completed", runId: "r1", engineLocator: null, item: waiting }),
      line(2, T, { type: "request.opened", ...request }),
      line(3, T, { type: "request.opened", ...request, responseMode: "message", resumedAfterRestart: true }),
    ]);
    expect(derived.openRequests[0]).toMatchObject({ restartQuestions: questions, responseMode: "message", resumedAfterRestart: true });
    expect(d.userInputs[0]).toMatchObject({ requestId: "req-q", responseMode: "message", resumedAfterRestart: true });
    expect(resolveBody("req-q", { release: "Hold" }, d)).toEqual({ outcome: "answered", answers: { release: "Hold" } });
  });

  it("surfaces requiredProfile metadata on decision requests while keeping choice-only validation", () => {
    const d = dockRequests([
      req("ask_prof", "decision", "Deploy to production?", {
        requiredProfile: "owner",
        options: [
          { id: "yes", label: "Deploy", consequence: "Ships now" },
          { id: "no", label: "Hold", consequence: "Waits" },
        ],
      }),
    ], {});
    expect(d.decisionRequiredProfiles.get("ask_prof")).toBe("owner");
    expect(d.userInputs[0]!.questions[0]).toMatchObject({ id: DECISION_QUESTION_ID, header: "Decision · owner", allowCustomAnswer: false });
    expect(resolveBody("ask_prof", { [DECISION_QUESTION_ID]: "yes" }, d)).toEqual({ outcome: "decided", optionId: "yes" });
    expect(resolveBody("ask_prof", { [DECISION_QUESTION_ID]: "freeform" }, d)).toBeNull();
  });

  it("answers a question with an option label and free text", () => {
    const [release] = dock.userInputs[0]!.questions;
    const answers = buildPendingUserInputAnswers(dock.userInputs[0]!.questions, {
      release: togglePendingUserInputOptionSelection(release!, undefined, "Hold"),
      notes: setPendingUserInputCustomAnswer(undefined, "Ship after the freeze"),
    });
    expect(resolveBody("req-q", answers!, dock)).toEqual({ outcome: "answered", answers: { release: "Hold", notes: "Ship after the freeze" } });
  });

  it("answers a decision with decided + the chosen option's id", () => {
    const q = dock.userInputs[1]!.questions[0]!;
    const answers = buildPendingUserInputAnswers([q], { [q.id]: togglePendingUserInputOptionSelection(q, undefined, "fix") });
    expect(resolveBody("ask_1", answers!, dock)).toEqual({ outcome: "decided", optionId: "fix" });
    expect(resolveBody("ask_1", { [DECISION_QUESTION_ID]: "Something else" }, dock)).toBeNull();
  });

  it("keeps two decision options with the same label apart", () => {
    const d = dockRequests([
      req("ask_2", "decision", "Which?", {
        options: [
          { id: "a", label: "Same", consequence: "first" },
          { id: "b", label: "Same", consequence: "second" },
        ],
      }),
    ], {});
    const q = d.userInputs[0]!.questions[0]!;
    const answers = buildPendingUserInputAnswers([q], { [q.id]: togglePendingUserInputOptionSelection(q, undefined, "b") });
    expect(resolveBody("ask_2", answers!, d)).toEqual({ outcome: "decided", optionId: "b" });
  });

  it("offers only approval decisions this client knows; only newer ones leave a dismiss", () => {
    const mixed = approvalReqItem("req-m", "it-m", "command", "ls", [
      { decision: "acceptOnce", label: "Once" },
      { decision: "accept", label: "Approve" },
      { decision: "decline", label: "Decline" },
    ]);
    const newer = approvalReqItem("req-n", "it-n", "command", "ls", [{ decision: "acceptOnce", label: "Once" }]);
    const d = dockRequests(
      [
        req("req-m", "approval", "Run?", { runId: "r1", itemId: "it-m" }),
        req("req-n", "approval", "Run?", { runId: "r1", itemId: "it-n" }),
      ],
      { "req-m": mixed, "req-n": newer },
    );
    expect(d.approvals.map((a) => a.options!.map((o) => o.decision))).toEqual([["accept", "decline"], ["cancel"]]);
  });

  it("docks a request of a newer kind as dismiss-only", () => {
    const d = dockRequests([req("req-z", "future_kind", "Something new")], {});
    expect(d.userInputs.map((u) => [u.requestId, u.responseCapability, u.dismissible, u.questions[0]!.question])).toEqual([
      ["req-z", "not_resumable", true, "Something new"],
    ]);
    expect(resolveBody("req-z", { anything: "x" }, d)).toBeNull();
  });

  it("uses a runless request's own item (RequestOpened.item)", () => {
    const own = item("t", "", "it-own", T, {
      type: "user_input_request",
      requestId: "req-own",
      questions: [{ id: "branch", header: "Branch", question: "Pick a branch", options: [{ label: "main", description: "" }, { label: "release", description: "" }] }],
    });
    const d = dockRequests([req("req-own", "question", "Pick a branch", { item: own })], {});
    expect(d.userInputs[0]!.questions.map((q) => q.id)).toEqual(["branch"]);
    expect(d.unloaded.size).toBe(0);
  });

  it("fails closed when a request's item is not loaded: shown, declinable or dismissible, never answered", () => {
    const d = dockRequests(
      [
        req("req-x", "approval", "Run it?", { runId: "r1", itemId: "it-x" }),
        req("req-y", "question", "Which one?", { runId: "r1", itemId: "it-y" }),
      ],
      {},
    );
    expect(d.approvals.map((a) => [a.requestId, a.detail, a.incomplete, a.options?.map((o) => o.decision)])).toEqual([
      ["req-x", "Run it?", "loadable", ["decline"]],
    ]);
    expect(d.userInputs.map((u) => [u.requestId, u.responseCapability, u.dismissible, u.questions[0]!.question])).toEqual([
      ["req-y", "not_resumable", true, "Which one?"],
    ]);
    expect([...d.unloaded]).toEqual(["req-x", "req-y"]);
    expect(resolveBody("req-y", { anything: "x" }, d)).toBeNull();
  });

  it("docks resend asks as Resend / Drop and signin asks as accept / cancel with no answers payload", () => {
    const d = dockRequests([
      req("resend:r1", "resend", "Your message may not have reached the agent.", { runId: "r1" }),
      req("signin:codex", "signin", "Sign in to Codex", { context: "Complete sign-in in the browser, then continue." }),
    ], {});
    expect(d.signinRequests.has("signin:codex")).toBe(true);
    expect(d.userInputs.map((u) => [u.requestId, u.dismissible, u.questions[0]!.allowCustomAnswer, u.questions[0]!.options.map((o) => o.label)])).toEqual([
      ["resend:r1", false, false, ["Resend", "Drop"]],
      ["signin:codex", true, false, ["Continue", "Cancel"]],
    ]);
    expect(resolveBody("resend:r1", { [RESEND_QUESTION_ID]: "Resend" }, d)).toEqual({ outcome: "resend" });
    expect(resolveBody("resend:r1", { [RESEND_QUESTION_ID]: "Drop" }, d)).toEqual({ outcome: "dropped" });
    expect(resolveBody("signin:codex", { [SIGNIN_QUESTION_ID]: "Continue" }, d)).toEqual({ outcome: "accept" });
    expect(resolveBody("signin:codex", { [SIGNIN_QUESTION_ID]: "Cancel" }, d)).toEqual({ outcome: "cancel" });
    // Arbitrary credential strings must never be echoed into resolve_request answers.
    expect(resolveBody("signin:codex", { [SIGNIN_QUESTION_ID]: "sk-test-token" }, d)).toBeNull();
  });

  it("displays non-empty failure context in resend dock questions and omits blank context", () => {
    const d = dockRequests([
      req("resend:r-ctx", "resend", "The engine could not start. Retry or drop?", {
        runId: "r-ctx",
        context: "  This Codex thread is already open in another client (active writer conflict).  ",
      }),
      req("resend:r-blank", "resend", "The engine could not start. Retry or drop?", { runId: "r-blank", context: "   " }),
    ], {});
    expect(d.userInputs.map((u) => [u.requestId, u.questions[0]!.question])).toEqual([
      ["resend:r-ctx", "The engine could not start. Retry or drop?\n\nThis Codex thread is already open in another client (active writer conflict)."],
      ["resend:r-blank", "The engine could not start. Retry or drop?"],
    ]);
  });

  it("classifies all 4 Computer Use approval categories and permission-needed dock cards", () => {
    const allowAlwaysOpts = [{ decision: "accept", label: "Allow once" }, { decision: "acceptAlways", label: "Always allow" }, { decision: "decline", label: "Deny" }];
    const d = dockRequests(
      [
        req("req-cua-app", "approval", "Use Notes", { runId: "r1", itemId: "it-cua-app", computerUseApp: { app: "Notes" } }),
        req("req-cua-site", "approval", "Use github.com", { runId: "r1", itemId: "it-cua-site" }),
        req("req-cua-sens", "approval", "Send email", { runId: "r1", itemId: "it-cua-sens", computerUseApp: { app: "Mail" } }),
        req("req-cua-front", "approval", "Bring Safari to front", { runId: "r1", itemId: "it-cua-front", computerUseApp: { app: "Safari" } }),
        req("req-cua-perm", "computer_use_permission", "Permission needed: Accessibility and Screen Recording", { runId: "r1" }),
        req("req-cua-unreachable", "permission_needed", "Helper did not answer", { runId: "r1" }),
      ],
      {
        "req-cua-app": approvalReqItem("req-cua-app", "it-cua-app", "computer_use_app", "Notes", allowAlwaysOpts),
        "req-cua-site": approvalReqItem("req-cua-site", "it-cua-site", "computer_use_site", "github.com", allowAlwaysOpts),
        "req-cua-sens": approvalReqItem("req-cua-sens", "it-cua-sens", "computer_use_sensitive", "send email to team", [{ decision: "accept", label: "Allow once" }, { decision: "decline", label: "Deny" }], { reason: "Outbox message ready" }),
        "req-cua-front": approvalReqItem("req-cua-front", "it-cua-front", "computer_use_bring_to_front", "Safari", [{ decision: "accept", label: "Allow once" }, { decision: "acceptForSession", label: "Always allow" }, { decision: "decline", label: "Deny" }]),
      },
    );

    expect(d.computerUseApprovals.get("req-cua-app")).toMatchObject({ category: "app", target: "Notes", allowAlways: true, acceptAlwaysDecision: "acceptAlways" });
    expect(d.computerUseApprovals.get("req-cua-site")).toMatchObject({ category: "site", target: "github.com", allowAlways: true });
    expect(d.computerUseApprovals.get("req-cua-sens")).toMatchObject({ category: "sensitive_action", target: "Mail", actionLabel: "send email to team", allowAlways: false });
    expect(d.computerUseApprovals.get("req-cua-front")).toMatchObject({ category: "bring_to_front", target: "Safari", allowAlways: true, acceptAlwaysDecision: "acceptForSession" });
    expect(d.computerUsePermissions).toHaveLength(2);
    expect(d.computerUsePermissions[0]).toMatchObject({ requestId: "req-cua-perm", missingPermissions: "Accessibility and Screen Recording", helperUnreachable: false });
    expect(d.computerUsePermissions[1]).toMatchObject({ requestId: "req-cua-unreachable", helperUnreachable: true });
  });

  it("docks host-emitted item-less cua_ app approvals and permission requests directly without marking them unloaded", () => {
    const d = dockRequests([
      req("cua_app_1234", "approval", "Allow GOAT to use Finder?", {
        runId: "r1",
        context: "GOAT's computer use wants to read and control Finder for this conversation.",
        computerUseApp: { app: "Finder" },
      }),
      req("cua_perm_5678", "approval", "Allow GOAT 2 Computer Use to control apps", {
        runId: "r1",
        context: "GOAT's computer use needs Accessibility and Screen & System Audio Recording.",
      }),
    ], {});

    expect(d.unloaded.size).toBe(0);
    expect(d.approvals).toHaveLength(1);
    expect(d.approvals[0]?.requestId).toBe("cua_app_1234");
    expect(d.computerUseApprovals.get("cua_app_1234")).toMatchObject({
      category: "app", target: "Finder", allowAlways: true, acceptAlwaysDecision: "acceptForSession",
    });
    expect(d.computerUsePermissions).toHaveLength(1);
    expect(d.computerUsePermissions[0]).toMatchObject({
      requestId: "cua_perm_5678", missingPermissions: "Accessibility and Screen Recording", helperUnreachable: false,
    });
  });

  it("shows the app name of the host's title and keeps the bundle id in the detail", () => {
    const card = (requestId: string, summary: string) =>
      req(requestId, "approval", summary, {
        runId: "r1",
        context: "GOAT's computer use wants to read and control Finder (com.apple.finder) for this conversation.",
        computerUseApp: { app: "com.apple.finder" },
      });
    const d = dockRequests([card("cua_new_host", "Allow GOAT to use Finder?"), card("req_not_the_host", "Allow GOAT to use Notes?")], {});
    expect(d.computerUseApprovals.get("cua_new_host")).toMatchObject({ category: "app", target: "Finder" });
    expect(d.computerUseApprovals.get("cua_new_host")?.detail).toContain("com.apple.finder");

    const wants = "GOAT's computer use wants to read and control Finder (com.apple.finder) for this conversation.";
    const scope = "Approve: this run only. Always allow this session: this conversation from now on, until revoked. Decline: not in this run.";
    const detail = (context: string) =>
      dockRequests([{ ...card("cua_text", "Allow GOAT to use Finder?"), context }], {}).computerUseApprovals.get("cua_text")?.detail;
    const translated = webT("cua.approvalDock.appDetail", { app: "Finder (com.apple.finder)" });
    expect(detail(`${wants} ${scope} Nothing is sent to Finder until you answer.`)).toBe(translated);
    expect(detail(`${wants}\nPurpose: tidy the desktop\n${scope}`)).toBe(`${translated}\ntidy the desktop`);
    const expiring = `${wants}\nPurpose: tidy\nThis approval request expires in 5 minute(s).\n${scope}`;
    expect(detail(expiring)).toBe(expiring);
    expect(d.computerUseApprovals.get("req_not_the_host")).toMatchObject({ target: "com.apple.finder" });
  });

  it("extracts Windows/Linux permission requirements and forwards inputMode on CUA approvals", () => {
    const d = dockRequests([
      req("cua_win_perm", "approval", "Windows security prompt active", {
        runId: "r1", context: "Blocked by UAC secure desktop and UI Automation helper missing.",
      }),
      req("cua_linux_perm", "approval", "Linux desktop setup required", {
        runId: "r1", context: "Enable AT-SPI (toolkit-accessibility) and approve the Wayland desktop portal.",
      }),
      {
        ...req("cua_fg_app", "approval", "Allow GOAT to use Firefox?", { runId: "r1", computerUseApp: { app: "Firefox" } }),
        inputMode: "foreground_only",
      } as never,
    ], {});

    expect(d.computerUsePermissions).toHaveLength(2);
    expect(d.computerUsePermissions[0]?.missingPermissions).toBe("Windows security prompt (UAC), Windows UI Automation");
    expect(d.computerUsePermissions[1]?.missingPermissions).toBe("Wayland desktop portal, AT-SPI accessibility");
    expect(d.computerUseApprovals.get("cua_fg_app")?.inputMode).toBe("foreground_only");
  });

  it("docks HostDesk item-less 'Paused, you used the screen' cua_ requests as live computerUseResumes without marking unloaded", () => {
    const d = dockRequests([
      req("cua_resume_9012", "approval", "Paused, you used the screen", {
        runId: "r1",
        context: "GOAT's computer use stopped sending input to apps when you used the mouse or keyboard. Approve to resume it (for every conversation using the screen); Decline keeps it paused.",
      }),
    ], {});

    expect(d.unloaded.size).toBe(0);
    expect(d.userInputs).toHaveLength(0);
    expect(d.approvals).toHaveLength(0);
    expect(d.computerUsePermissions).toHaveLength(0);
    expect(d.computerUseResumes).toHaveLength(1);
    expect(d.computerUseResumes[0]).toMatchObject({ requestId: "cua_resume_9012", summary: "Paused, you used the screen" });
  });

  it("classifies secret and handoff requests as interactive dock entries without flattening to unloaded", () => {
    const d = dockRequests([
      req("sec-1", "secret", "Need API key", {
        runId: "r1",
        secret: { kind: "secret", label: "Staging API key", reason: "Used for staging verification", siteOrigin: "https://staging.example.com" },
      }),
      req("ho-1", "handoff", "Complete browser login", {
        runId: "r1",
        handoff: { target: { kind: "browser", tabId: "tab-9" }, title: "Finish sign-in in browser", location: "The agent's browser tab" },
      }),
      req("sec-missing", "secret", "Missing secret payload", { runId: "r1" }),
      req("ho-missing", "handoff", "Missing handoff payload", { runId: "r1" }),
    ], {});

    expect(d.secretRequests.has("sec-1")).toBe(true);
    expect(d.secretRequests.get("sec-1")?.secret.label).toBe("Staging API key");
    expect(d.handoffRequests.has("ho-1")).toBe(true);
    expect(d.handoffRequests.get("ho-1")?.handoff.title).toBe("Finish sign-in in browser");
    expect(d.unloaded.has("sec-1")).toBe(false);
    expect(d.unloaded.has("ho-1")).toBe(false);
    expect(d.unloaded.has("sec-missing")).toBe(true);
    expect(d.unloaded.has("ho-missing")).toBe(true);
    expect(d.userInputs.map((u) => [u.requestId, u.responseCapability, u.questions[0]?.id])).toEqual([
      ["sec-1", "live", SECRET_QUESTION_ID],
      ["ho-1", "live", HANDOFF_QUESTION_ID],
      ["sec-missing", "not_resumable", "unloaded:sec-missing"],
      ["ho-missing", "not_resumable", "unloaded:ho-missing"],
    ]);
    expect(resolveBody("sec-1", { [SECRET_QUESTION_ID]: "super-secret" }, d)).toBeNull();
    expect(resolveBody("ho-1", { [HANDOFF_QUESTION_ID]: "done" }, d)).toBeNull();
  });

  it("strips acceptForSession and acceptAlways for codeCellApproval requests", () => {
    const meta = {
      cellId: "cell-42", lineageId: "lin-7", blockedStep: 2, blockedPath: "worktree.remove",
      blockedLine: 4, blockedArgsSummary: '{"worktreePath":"/repo/.wt/feature"}', scriptBlobId: "blob-abc-123",
    };
    const withAllOptions = approvalReqItem("req-cc-1", "it-cc-1", "permission", "worktree.remove", [
      { decision: "accept", label: "Approve" },
      { decision: "acceptForSession", label: "Always allow this session" },
      { decision: "acceptAlways", label: "Always allow" },
      { decision: "decline", label: "Decline" },
      { decision: "cancel", label: "Cancel" },
    ]);
    const withoutOptions = approvalReqItem("req-cc-2", "it-cc-2", "permission", "project.delete");

    const d = dockRequests(
      [
        req("req-cc-1", "approval", "Approve worktree.remove?", { runId: "r1", itemId: "it-cc-1", codeCellApproval: meta }),
        req("req-cc-2", "approval", "Approve project.delete?", { runId: "r1", itemId: "it-cc-2", codeCellApproval: meta }),
      ],
      { "req-cc-1": withAllOptions, "req-cc-2": withoutOptions },
    );

    expect(d.approvals).toHaveLength(2);
    expect(d.approvals[0]!.options!.map((o) => o.decision)).toEqual(["accept", "decline", "cancel"]);
    expect(d.approvals[1]!.options!.map((o) => o.decision)).toEqual(["cancel", "decline", "accept"]);
    expect(d.codeCellApprovals.get("req-cc-1")).toEqual(meta);
    expect(d.codeCellApprovals.get("req-cc-2")).toEqual(meta);
  });

  it("docks item-less computer_use.request, generic approvals, and empty-options approval items as live approvals", () => {
    const emptyOptsItem = approvalReqItem("req-empty-opts", "it-empty", "permission", "Allow action?", []);
    const codeCellMeta = {
      cellId: "cell-99", lineageId: "lin-99", blockedStep: 1, blockedPath: "computer_use.request",
      blockedLine: 3, blockedArgsSummary: '{"apps":["com.apple.calculator"]}', scriptBlobId: "blob-cua-99",
    };

    const d = dockRequests(
      [
        req("req_calc_1", "approval", "Allow computer use for com.apple.calculator: Open Calculator and compute 2+2", {
          context: "Requested computer use for apps: com.apple.calculator.\nPurpose: Open Calculator and compute 2+2",
        }),
        req("req_cua_generic", "approval", "Allow computer use: Inspect front dialog", {
          context: "Requested computer use for this thread.\nPurpose: Inspect front dialog",
        }),
        req("req_generic_approval", "approval", "Approve deploying release candidate?", { context: "Targets staging cluster." }),
        req("req-empty-opts", "approval", "Allow action?", { runId: "r1", itemId: "it-empty" }),
        req("req_cua_codecell", "approval", "Allow computer use for com.apple.calculator: Scripted step", {
          context: "Requested computer use for apps: com.apple.calculator.\nPurpose: Scripted step",
          codeCellApproval: codeCellMeta,
        }),
      ],
      { "req-empty-opts": emptyOptsItem },
    );

    expect(d.unloaded.size).toBe(0);
    expect(d.userInputs).toHaveLength(0);
    expect(d.approvals.map((a) => a.requestId)).toEqual(["req_calc_1", "req_cua_generic", "req_generic_approval", "req-empty-opts", "req_cua_codecell"]);
    expect(d.computerUseApprovals.get("req_calc_1")).toMatchObject({ category: "app", target: "com.apple.calculator", allowAlways: true, acceptAlwaysDecision: "acceptForSession" });
    expect(d.computerUseApprovals.get("req_cua_generic")).toMatchObject({ category: "app", target: "Desktop", allowAlways: true, acceptAlwaysDecision: "acceptForSession" });
    expect(d.approvals[2]!.options!.map((o) => o.decision)).toEqual(expect.arrayContaining(["accept", "decline"]));
    expect(d.approvals[3]!.options!.map((o) => o.decision)).toEqual(expect.arrayContaining(["accept", "decline"]));
    expect(d.computerUseApprovals.get("req_cua_codecell")).toMatchObject({ target: "com.apple.calculator", allowAlways: false });
    expect(d.approvals[4]!.options!.map((o) => o.decision)).toEqual(["cancel", "decline", "accept"]);
  });
});
