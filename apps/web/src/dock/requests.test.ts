// Lane F seam tests (needs-you dock): GOAT 2 open requests -> v1 pending shapes, and v1's own answer
// helpers -> resolve_request bodies.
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
} from "./requests.ts";
import { webT } from "../i18n/index.ts";

const T = "2026-11-28T01:00:00.000Z";
const approvalItem = item("t", "r1", "it-a", T, {
  type: "approval_request",
  requestId: "req-a",
  requestKind: "command",
  prompt: "pnpm -r typecheck",
  reason: "Runs the checks.",
  options: [
    { decision: "accept", label: "Approve" },
    { decision: "acceptForSession", label: "Always allow this session" },
    { decision: "decline", label: "Decline" },
  ],
});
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
    const result = dockRequests([{ requestId: "usage_limit:1:r1", runId: null, itemId: null, kind: "usage_limit", summary: "Rate limited", at: T }], {});
    expect(result.userInputs).toEqual([]);
    expect(result.approvals).toEqual([]);
    expect(result.unloaded.size).toBe(0);
  });

  it("loads a runless goat_ask question by its item and request identities", () => {
    const waiting = item("t", "r1", "item_req_ask", T, { type: "user_input_request", requestId: "req_ask", questions: [{ id: "release", header: "Release", question: "Which release?", options: [{ label: "Hold", description: "Wait" }] }] });
    let state: HostState = { ...emptyState(), threads: { t: emptyThread("t", "s1") } };
    for (const event of [
      line(1, T, { type: "item.completed", runId: "r1", engineLocator: null, item: waiting }),
      line(2, T, { type: "request.opened", requestId: "req_ask", runId: null, itemId: "item_req_ask", kind: "question", summary: "Which release?" }),
    ]) state = apply(state, { type: "thread_event", subId: "s1", threadId: "t", line: event }).state;
    const derived = deriveThread(state.threads.t);
    const dock = dockRequests(derived.openRequests, derived.requestItems);
    expect(dock.userInputs[0]?.questions[0]?.options.map((option) => option.label)).toEqual(["Hold"]);
    expect(dock.unloaded.has("req_ask")).toBe(false);
  });
  it("does not match a runless request to an item belonging to a different request", () => {
    const waiting = item("t", "r1", "item_req_ask", T, { type: "user_input_request", requestId: "other", questions: [{ id: "release", header: "Release", question: "Which release?", options: [{ label: "Hold", description: "Wait" }] }] });
    let state: HostState = { ...emptyState(), threads: { t: emptyThread("t", "s1") } };
    for (const event of [
      line(1, T, { type: "item.completed", runId: "r1", engineLocator: null, item: waiting }),
      line(2, T, { type: "request.opened", requestId: "req_ask", runId: null, itemId: "item_req_ask", kind: "question", summary: "Which release?" }),
    ]) state = apply(state, { type: "thread_event", subId: "s1", threadId: "t", line: event }).state;
    const derived = deriveThread(state.threads.t);
    expect(dockRequests(derived.openRequests, derived.requestItems).unloaded.has("req_ask")).toBe(true);
  });
  it("leaves an ambiguous runless request unloaded", () => {
    const question = { type: "user_input_request" as const, requestId: "req_ask", questions: [{ id: "q", header: "Question", question: "Choose?", options: [{ label: "Hold", description: "Wait" }] }] };
    let state: HostState = { ...emptyState(), threads: { t: emptyThread("t", "s1") } };
    for (const event of [
      line(1, T, { type: "item.completed", runId: "r1", engineLocator: null, item: item("t", "r1", "same", T, question) }),
      line(2, T, { type: "item.completed", runId: "r2", engineLocator: null, item: item("t", "r2", "same", T, question) }),
      line(3, T, { type: "request.opened", requestId: "req_ask", runId: null, itemId: "same", kind: "question", summary: "Choose?" }),
    ]) state = apply(state, { type: "thread_event", subId: "s1", threadId: "t", line: event }).state;
    const derived = deriveThread(state.threads.t);
    expect(dockRequests(derived.openRequests, derived.requestItems).unloaded.has("req_ask")).toBe(true);
  });
  it("renders a host request using its referenced engine item despite different request IDs", () => {
    const approval = item("t", "r1", "item-1", T, { type: "approval_request", requestId: "codex:1:0", requestKind: "command", prompt: "echo hello", options: [{ decision: "accept", label: "Approve" }, { decision: "decline", label: "Decline" }] });
    let state: HostState = { ...emptyState(), threads: { t: emptyThread("t", "s1") } };
    for (const event of [
      line(1, T, { type: "item.completed", runId: "r1", engineLocator: null, item: approval }),
      line(2, T, { type: "request.opened", requestId: "req_host", runId: "r1", itemId: "item-1", kind: "approval", summary: "Run command?" }),
    ]) {
      state = apply(state, { type: "thread_event", subId: "s1", threadId: "t", line: event }).state;
    }
    const derived = deriveThread(state.threads.t);
    const dock = dockRequests(derived.openRequests, derived.requestItems);
    expect(dock.approvals[0]?.requestId).toBe("req_host");
    expect(dock.approvals[0]?.options?.map((option) => option.label)).toEqual(["Approve", "Decline"]);
    expect(dock.unloaded.has("req_host")).toBe(false);
  });
  it("correlates questions by run and item, including when an engine reuses an item ID", () => {
    const old = item("t", "old", "same", T, { type: "user_input_request", requestId: "old-native", questions: [{ id: "old", header: "Old", question: "Old?", options: [] }] });
    const current = item("t", "new", "same", T, { type: "user_input_request", requestId: "native:1", questions: [{ id: "q", header: "New", question: "Choose?", options: [{ label: "Yes", description: "Proceed" }], allowCustomAnswer: true }] });
    let state: HostState = { ...emptyState(), threads: { t: emptyThread("t", "s1") } };
    for (const event of [
      line(1, T, { type: "item.completed", runId: "new", engineLocator: null, item: current }),
      line(2, T, { type: "item.completed", runId: "old", engineLocator: null, item: old }),
      line(3, T, { type: "request.opened", requestId: "req_question", runId: "new", itemId: "same", kind: "question", summary: "Choose?" }),
    ]) state = apply(state, { type: "thread_event", subId: "s1", threadId: "t", line: event }).state;
    const derived = deriveThread(state.threads.t);
    const dock = dockRequests(derived.openRequests, derived.requestItems);
    expect(dock.userInputs[0]).toMatchObject({ requestId: "req_question", questions: [{ id: "q", question: "Choose?", allowCustomAnswer: true }] });
    expect(dock.unloaded.has("req_question")).toBe(false);
    const missing = dockRequests([{ requestId: "req_other", runId: "other", itemId: "same", kind: "question", summary: "Choose?" }], derived.requestItems);
    expect(missing.unloaded.has("req_other")).toBe(true);
  });
  it.each(["command", "file-change", "mcp-elicitation"] as const)("projects a mismatched %s approval under the host ID", (requestKind) => {
    const waiting = item("t", "r1", "item-1", T, { type: "approval_request", requestId: "provider:1", requestKind, prompt: "Approve?", options: [{ decision: "accept", label: "Approve" }, { decision: "decline", label: "Decline" }] });
    let state: HostState = { ...emptyState(), threads: { t: emptyThread("t", "s1") } };
    for (const event of [
      line(1, T, { type: "item.completed", runId: "r1", engineLocator: null, item: waiting }),
      line(2, T, { type: "request.opened", requestId: "req_host", runId: "r1", itemId: "item-1", kind: "approval", summary: "Approve?" }),
    ]) state = apply(state, { type: "thread_event", subId: "s1", threadId: "t", line: event }).state;
    const derived = deriveThread(state.threads.t);
    const dock = dockRequests(derived.openRequests, derived.requestItems);
    expect(dock.approvals[0]).toMatchObject({ requestId: "req_host", requestKind, options: [{ decision: "accept" }, { decision: "decline" }] });
    expect(dock.unloaded.has("req_host")).toBe(false);
  });
  const open = [
    { requestId: "req-q", runId: "r1", itemId: "it-q", kind: "question" as const, summary: "Which release?", at: T },
    { requestId: "req-a", runId: "r1", itemId: "it-a", kind: "approval" as const, summary: "Run checks?", at: T },
    {
      requestId: "ask_1",
      runId: null,
      itemId: null,
      kind: "decision" as const,
      summary: "Merge PR #7712?",
      context: "CI is green.",
      recommended: "merge",
      options: [
        { id: "merge", label: "Merge", consequence: "Lands now" },
        { id: "fix", label: "Fix first", consequence: "Reviewer fixes nits" },
        { id: "later", label: "Not now", consequence: "Stays open" },
      ],
    },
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
    expect(decision.options.map((o) => o.description)).toEqual([
      "Lands now (Recommended)",
      "Reviewer fixes nits",
      "Stays open",
    ]);
  });

  it("exposes recovered message mode while keeping the question dismissible", () => {
    const request = { ...open[0]!, responseMode: "message" as const, resumedAfterRestart: true };
    const result = dockRequests([request], { "req-q": questionItem });
    expect(result.userInputs[0]).toMatchObject({ responseMode: "message", responseCapability: "live", resumedAfterRestart: true, dismissible: true });
    expect(resolveBody("req-q", { release: "Hold" }, result)).toEqual({ outcome: "answered", answers: { release: "Hold" } });
  });
  it("projects a recovered mismatched-ID question with its restart fields", () => {
    const waiting = item("t", "r1", "it-q", T, { type: "user_input_request", requestId: "provider:1", questions: [{ id: "release", header: "Release", question: "Which release?", options: [{ label: "Hold", description: "Wait" }] }] });
    let state: HostState = { ...emptyState(), threads: { t: emptyThread("t", "s1") } };
    const request = { requestId: "req-q", runId: "r1", itemId: "it-q", kind: "question" as const, summary: "Which release?", restartQuestions: [{ id: "release", header: "Release", question: "Which release?", options: [{ label: "Hold", description: "Wait" }] }] };
    for (const event of [
      line(1, T, { type: "item.completed", runId: "r1", engineLocator: null, item: waiting }),
      line(2, T, { type: "request.opened", ...request }),
      line(3, T, { type: "request.opened", ...request, responseMode: "message", resumedAfterRestart: true }),
    ]) state = apply(state, { type: "thread_event", subId: "s1", threadId: "t", line: event }).state;
    const derived = deriveThread(state.threads.t);
    expect(derived.openRequests[0]).toMatchObject({ restartQuestions: request.restartQuestions, responseMode: "message", resumedAfterRestart: true });
    const dock = dockRequests(derived.openRequests, derived.requestItems);
    expect(dock.userInputs[0]).toMatchObject({ requestId: "req-q", responseMode: "message", resumedAfterRestart: true });
    expect(resolveBody("req-q", { release: "Hold" }, dock)).toEqual({ outcome: "answered", answers: { release: "Hold" } });
  });

  it("surfaces requiredProfile metadata on decision requests while keeping choice-only validation", () => {
    const d = dockRequests(
      [
        {
          requestId: "ask_prof",
          runId: null,
          itemId: null,
          kind: "decision",
          summary: "Deploy to production?",
          requiredProfile: "owner",
          options: [
            { id: "yes", label: "Deploy", consequence: "Ships now" },
            { id: "no", label: "Hold", consequence: "Waits" },
          ],
        },
      ],
      {},
    );
    expect(d.decisionRequiredProfiles.get("ask_prof")).toBe("owner");
    expect(d.userInputs[0]!.questions[0]).toMatchObject({
      id: DECISION_QUESTION_ID,
      header: "Decision · owner",
      allowCustomAnswer: false,
    });
    expect(resolveBody("ask_prof", { [DECISION_QUESTION_ID]: "yes" }, d)).toEqual({
      outcome: "decided",
      optionId: "yes",
    });
    expect(resolveBody("ask_prof", { [DECISION_QUESTION_ID]: "freeform" }, d)).toBeNull();
  });

  it("answers a question with an option label and free text", () => {
    const [release, notes] = dock.userInputs[0]!.questions;
    const drafts = {
      release: togglePendingUserInputOptionSelection(release!, undefined, "Hold"),
      notes: setPendingUserInputCustomAnswer(undefined, "Ship after the freeze"),
    };
    const answers = buildPendingUserInputAnswers(dock.userInputs[0]!.questions, drafts);
    expect(resolveBody("req-q", answers!, dock)).toEqual({
      outcome: "answered",
      answers: { release: "Hold", notes: "Ship after the freeze" },
    });
  });

  it("answers a decision with decided + the chosen option's id", () => {
    const q = dock.userInputs[1]!.questions[0]!;
    // The panel toggles an option by its value, which is the decision option's id.
    const answers = buildPendingUserInputAnswers([q], {
      [q.id]: togglePendingUserInputOptionSelection(q, undefined, "fix"),
    });
    expect(resolveBody("ask_1", answers!, dock)).toEqual({ outcome: "decided", optionId: "fix" });
    expect(resolveBody("ask_1", { [DECISION_QUESTION_ID]: "Something else" }, dock)).toBeNull();
  });

  it("keeps two decision options with the same label apart", () => {
    const d = dockRequests(
      [
        {
          requestId: "ask_2",
          runId: null,
          itemId: null,
          kind: "decision",
          summary: "Which?",
          options: [
            { id: "a", label: "Same", consequence: "first" },
            { id: "b", label: "Same", consequence: "second" },
          ],
        },
      ],
      {},
    );
    const q = d.userInputs[0]!.questions[0]!;
    const answers = buildPendingUserInputAnswers([q], {
      [q.id]: togglePendingUserInputOptionSelection(q, undefined, "b"),
    });
    expect(resolveBody("ask_2", answers!, d)).toEqual({ outcome: "decided", optionId: "b" });
  });

  it("offers only approval decisions this client knows; only newer ones leave a dismiss", () => {
    const mixed = item("t", "r1", "it-m", T, {
      type: "approval_request",
      requestId: "req-m",
      requestKind: "command",
      prompt: "ls",
      options: [
        { decision: "acceptOnce", label: "Once" },
        { decision: "accept", label: "Approve" },
        { decision: "decline", label: "Decline" },
      ],
    });
    const newer = item("t", "r1", "it-n", T, {
      type: "approval_request",
      requestId: "req-n",
      requestKind: "command",
      prompt: "ls",
      options: [{ decision: "acceptOnce", label: "Once" }],
    });
    const d = dockRequests(
      [
        { requestId: "req-m", runId: "r1", itemId: "it-m", kind: "approval", summary: "Run?", at: T },
        { requestId: "req-n", runId: "r1", itemId: "it-n", kind: "approval", summary: "Run?", at: T },
      ],
      { "req-m": mixed, "req-n": newer },
    );
    expect(d.approvals.map((a) => a.options!.map((o) => o.decision))).toEqual([
      ["accept", "decline"],
      ["cancel"],
    ]);
  });

  it("docks a request of a newer kind as dismiss-only", () => {
    const d = dockRequests(
      [{ requestId: "req-z", runId: null, itemId: null, kind: "future_kind", summary: "Something new", at: T }],
      {},
    );
    expect(
      d.userInputs.map((u) => [u.requestId, u.responseCapability, u.dismissible, u.questions[0]!.question]),
    ).toEqual([["req-z", "not_resumable", true, "Something new"]]);
    expect(resolveBody("req-z", { anything: "x" }, d)).toBeNull();
  });

  it("uses a runless request's own item (RequestOpened.item)", () => {
    const own = item("t", "", "it-own", T, {
      type: "user_input_request",
      requestId: "req-own",
      questions: [
        {
          id: "branch",
          header: "Branch",
          question: "Pick a branch",
          options: [
            { label: "main", description: "" },
            { label: "release", description: "" },
          ],
        },
      ],
    });
    const d = dockRequests(
      [{ requestId: "req-own", runId: null, itemId: null, kind: "question", summary: "Pick a branch", item: own }],
      {},
    );
    expect(d.userInputs[0]!.questions.map((q) => q.id)).toEqual(["branch"]);
    expect(d.unloaded.size).toBe(0);
  });

  it("fails closed when a request's item is not loaded: shown, declinable or dismissible, never answered", () => {
    const d = dockRequests(
      [
        { requestId: "req-x", runId: "r1", itemId: "it-x", kind: "approval", summary: "Run it?", at: T },
        { requestId: "req-y", runId: "r1", itemId: "it-y", kind: "question", summary: "Which one?", at: T },
      ],
      {},
    );
    expect(d.approvals.map((a) => [a.requestId, a.detail, a.incomplete, a.options?.map((o) => o.decision)])).toEqual([["req-x", "Run it?", "loadable", ["decline"]]]);
    expect(
      d.userInputs.map((u) => [u.requestId, u.responseCapability, u.dismissible, u.questions[0]!.question]),
    ).toEqual([["req-y", "not_resumable", true, "Which one?"]]);
    expect([...d.unloaded]).toEqual(["req-x", "req-y"]);
    expect(resolveBody("req-y", { anything: "x" }, d)).toBeNull();
  });

  it("docks resend asks as Resend / Drop and signin asks as accept / cancel with no answers payload", () => {
    const d = dockRequests(
      [
        {
          requestId: "resend:r1",
          runId: "r1",
          itemId: null,
          kind: "resend",
          summary: "Your message may not have reached the agent.",
          at: T,
        },
        {
          requestId: "signin:codex",
          runId: null,
          itemId: null,
          kind: "signin",
          summary: "Sign in to Codex",
          context: "Complete sign-in in the browser, then continue.",
          at: T,
        },
      ],
      {},
    );
    expect(d.signinRequests.has("signin:codex")).toBe(true);
    expect(
      d.userInputs.map((u) => [
        u.requestId,
        u.dismissible,
        u.questions[0]!.allowCustomAnswer,
        u.questions[0]!.options.map((o) => o.label),
      ]),
    ).toEqual([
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
    const d = dockRequests(
      [
        {
          requestId: "resend:r-ctx",
          runId: "r-ctx",
          itemId: null,
          kind: "resend",
          summary: "The engine could not start. Retry or drop?",
          context: "  This Codex thread is already open in another client (active writer conflict).  ",
          at: T,
        },
        {
          requestId: "resend:r-blank",
          runId: "r-blank",
          itemId: null,
          kind: "resend",
          summary: "The engine could not start. Retry or drop?",
          context: "   ",
          at: T,
        },
      ],
      {},
    );
    expect(d.userInputs.map((u) => [u.requestId, u.questions[0]!.question])).toEqual([
      [
        "resend:r-ctx",
        "The engine could not start. Retry or drop?\n\nThis Codex thread is already open in another client (active writer conflict).",
      ],
      ["resend:r-blank", "The engine could not start. Retry or drop?"],
    ]);
  });

  it("classifies all 4 Computer Use approval categories and permission-needed dock cards", () => {
    const appItem = item("t", "r1", "it-cua-app", T, {
      type: "approval_request",
      requestId: "req-cua-app",
      requestKind: "computer_use_app",
      prompt: "Notes",
      options: [
        { decision: "accept", label: "Allow once" },
        { decision: "acceptAlways", label: "Always allow" },
        { decision: "decline", label: "Deny" },
      ],
    });
    const siteItem = item("t", "r1", "it-cua-site", T, {
      type: "approval_request",
      requestId: "req-cua-site",
      requestKind: "computer_use_site",
      prompt: "github.com",
      options: [
        { decision: "accept", label: "Allow once" },
        { decision: "acceptAlways", label: "Always allow" },
        { decision: "decline", label: "Deny" },
      ],
    });
    const sensitiveItem = item("t", "r1", "it-cua-sens", T, {
      type: "approval_request",
      requestId: "req-cua-sens",
      requestKind: "computer_use_sensitive",
      prompt: "send email to team",
      reason: "Outbox message ready",
      options: [
        { decision: "accept", label: "Allow once" },
        { decision: "decline", label: "Deny" },
      ],
    });
    const frontItem = item("t", "r1", "it-cua-front", T, {
      type: "approval_request",
      requestId: "req-cua-front",
      requestKind: "computer_use_bring_to_front",
      prompt: "Safari",
      options: [
        { decision: "accept", label: "Allow once" },
        { decision: "acceptForSession", label: "Always allow" },
        { decision: "decline", label: "Deny" },
      ],
    });

    const d = dockRequests(
      [
        {
          requestId: "req-cua-app",
          runId: "r1",
          itemId: "it-cua-app",
          kind: "approval",
          summary: "Use Notes",
          computerUseApp: { app: "Notes" },
          at: T,
        },
        {
          requestId: "req-cua-site",
          runId: "r1",
          itemId: "it-cua-site",
          kind: "approval",
          summary: "Use github.com",
          at: T,
        },
        {
          requestId: "req-cua-sens",
          runId: "r1",
          itemId: "it-cua-sens",
          kind: "approval",
          summary: "Send email",
          computerUseApp: { app: "Mail" },
          at: T,
        },
        {
          requestId: "req-cua-front",
          runId: "r1",
          itemId: "it-cua-front",
          kind: "approval",
          summary: "Bring Safari to front",
          computerUseApp: { app: "Safari" },
          at: T,
        },
        {
          requestId: "req-cua-perm",
          runId: "r1",
          itemId: null,
          kind: "computer_use_permission",
          summary: "Permission needed: Accessibility and Screen Recording",
          at: T,
        },
        {
          requestId: "req-cua-unreachable",
          runId: "r1",
          itemId: null,
          kind: "permission_needed",
          summary: "Helper did not answer",
          at: T,
        },
      ],
      {
        "req-cua-app": appItem,
        "req-cua-site": siteItem,
        "req-cua-sens": sensitiveItem,
        "req-cua-front": frontItem,
      },
    );

    expect(d.computerUseApprovals.get("req-cua-app")).toMatchObject({
      category: "app",
      target: "Notes",
      allowAlways: true,
      acceptAlwaysDecision: "acceptAlways",
    });
    expect(d.computerUseApprovals.get("req-cua-site")).toMatchObject({
      category: "site",
      target: "github.com",
      allowAlways: true,
    });
    expect(d.computerUseApprovals.get("req-cua-sens")).toMatchObject({
      category: "sensitive_action",
      target: "Mail",
      actionLabel: "send email to team",
      allowAlways: false,
    });
    expect(d.computerUseApprovals.get("req-cua-front")).toMatchObject({
      category: "bring_to_front",
      target: "Safari",
      allowAlways: true,
      acceptAlwaysDecision: "acceptForSession",
    });

    expect(d.computerUsePermissions).toHaveLength(2);
    expect(d.computerUsePermissions[0]).toMatchObject({
      requestId: "req-cua-perm",
      missingPermissions: "Accessibility and Screen Recording",
      helperUnreachable: false,
    });
    expect(d.computerUsePermissions[1]).toMatchObject({
      requestId: "req-cua-unreachable",
      helperUnreachable: true,
    });
  });

  it("docks host-emitted item-less cua_ app approvals and permission requests directly without marking them unloaded", () => {
    const d = dockRequests(
      [
        {
          requestId: "cua_app_1234",
          runId: "r1",
          itemId: null,
          kind: "approval",
          summary: "Allow GOAT to use Finder?",
          context: "GOAT's computer use wants to read and control Finder for this conversation.",
          computerUseApp: { app: "Finder" },
          at: T,
        },
        {
          requestId: "cua_perm_5678",
          runId: "r1",
          itemId: null,
          kind: "approval",
          summary: "Allow GOAT 2 Computer Use to control apps",
          context: "GOAT's computer use needs Accessibility and Screen & System Audio Recording.",
          at: T,
        },
      ],
      {},
    );

    expect(d.unloaded.size).toBe(0);
    expect(d.approvals).toHaveLength(1);
    expect(d.approvals[0]?.requestId).toBe("cua_app_1234");
    expect(d.computerUseApprovals.get("cua_app_1234")).toMatchObject({
      category: "app",
      target: "Finder",
      allowAlways: true,
      acceptAlwaysDecision: "acceptForSession",
    });
    expect(d.computerUsePermissions).toHaveLength(1);
    expect(d.computerUsePermissions[0]).toMatchObject({
      requestId: "cua_perm_5678",
      missingPermissions: "Accessibility and Screen Recording",
      helperUnreachable: false,
    });
  });

  it("shows the app name of the host's title and keeps the bundle id in the detail", () => {
    const card = (requestId: string, summary: string) => ({
      requestId,
      runId: "r1",
      itemId: null,
      kind: "approval" as const,
      summary,
      context: "GOAT's computer use wants to read and control Finder (com.apple.finder) for this conversation.",
      computerUseApp: { app: "com.apple.finder" },
      at: T,
    });
    const d = dockRequests(
      [card("cua_new_host", "Allow GOAT to use Finder?"), card("req_not_the_host", "Allow GOAT to use Notes?")],
      {},
    );
    expect(d.computerUseApprovals.get("cua_new_host")).toMatchObject({ category: "app", target: "Finder" });
    expect(d.computerUseApprovals.get("cua_new_host")?.detail).toContain("com.apple.finder");
    // Both texts the host writes are shown in the interface language; one that says more stays whole.
    const wants = "GOAT's computer use wants to read and control Finder (com.apple.finder) for this conversation.";
    const scope =
      "Approve: this run only. Always allow this session: this conversation from now on, until revoked. Decline: not in this run.";
    const detail = (context: string) =>
      dockRequests([{ ...card("cua_text", "Allow GOAT to use Finder?"), context }], {}).computerUseApprovals.get("cua_text")
        ?.detail;
    const translated = webT("cua.approvalDock.appDetail", { app: "Finder (com.apple.finder)" });
    expect(detail(wants + " " + scope + " Nothing is sent to Finder until you answer.")).toBe(translated);
    expect(detail(wants + "\nPurpose: tidy the desktop\n" + scope)).toBe(translated + "\ntidy the desktop");
    const expiring = wants + "\nPurpose: tidy\nThis approval request expires in 5 minute(s).\n" + scope;
    expect(detail(expiring)).toBe(expiring);
    // Only the host's own card may name the app: any other request shows the id it asks for.
    expect(d.computerUseApprovals.get("req_not_the_host")).toMatchObject({ target: "com.apple.finder" });
  });

  it("extracts Windows/Linux permission requirements and forwards inputMode on CUA approvals", () => {
    const d = dockRequests(
      [
        {
          requestId: "cua_win_perm",
          runId: "r1",
          itemId: null,
          kind: "approval",
          summary: "Windows security prompt active",
          context: "Blocked by UAC secure desktop and UI Automation helper missing.",
          at: T,
        },
        {
          requestId: "cua_linux_perm",
          runId: "r1",
          itemId: null,
          kind: "approval",
          summary: "Linux desktop setup required",
          context: "Enable AT-SPI (toolkit-accessibility) and approve the Wayland desktop portal.",
          at: T,
        },
        {
          requestId: "cua_fg_app",
          runId: "r1",
          itemId: null,
          kind: "approval",
          summary: "Allow GOAT to use Firefox?",
          computerUseApp: { app: "Firefox" },
          inputMode: "foreground_only",
          at: T,
        } as never,
      ],
      {},
    );

    expect(d.computerUsePermissions).toHaveLength(2);
    expect(d.computerUsePermissions[0]?.missingPermissions).toBe("Windows security prompt (UAC), Windows UI Automation");
    expect(d.computerUsePermissions[1]?.missingPermissions).toBe("Wayland desktop portal, AT-SPI accessibility");
    expect(d.computerUseApprovals.get("cua_fg_app")?.inputMode).toBe("foreground_only");
  });

  it("docks HostDesk item-less 'Paused, you used the screen' cua_ requests as live computerUseResumes without marking unloaded", () => {
    const d = dockRequests(
      [
        {
          requestId: "cua_resume_9012",
          runId: "r1",
          itemId: null,
          kind: "approval",
          summary: "Paused, you used the screen",
          context:
            "GOAT's computer use stopped sending input to apps when you used the mouse or keyboard. Approve to resume it (for every conversation using the screen); Decline keeps it paused.",
          at: T,
        },
      ],
      {},
    );

    expect(d.unloaded.size).toBe(0);
    expect(d.userInputs).toHaveLength(0);
    expect(d.approvals).toHaveLength(0);
    expect(d.computerUsePermissions).toHaveLength(0);
    expect(d.computerUseResumes).toHaveLength(1);
    expect(d.computerUseResumes[0]).toMatchObject({
      requestId: "cua_resume_9012",
      summary: "Paused, you used the screen",
    });
  });

  it("classifies secret and handoff requests as interactive dock entries without flattening to unloaded", () => {
    const d = dockRequests(
      [
        {
          requestId: "sec-1",
          runId: "r1",
          itemId: null,
          kind: "secret",
          summary: "Need API key",
          at: T,
          secret: {
            kind: "secret",
            label: "Staging API key",
            reason: "Used for staging verification",
            siteOrigin: "https://staging.example.com",
          },
        },
        {
          requestId: "ho-1",
          runId: "r1",
          itemId: null,
          kind: "handoff",
          summary: "Complete browser login",
          at: T,
          handoff: {
            target: { kind: "browser", tabId: "tab-9" },
            title: "Finish sign-in in browser",
            location: "The agent's browser tab",
          },
        },
        {
          requestId: "sec-missing",
          runId: "r1",
          itemId: null,
          kind: "secret",
          summary: "Missing secret payload",
          at: T,
        },
        {
          requestId: "ho-missing",
          runId: "r1",
          itemId: null,
          kind: "handoff",
          summary: "Missing handoff payload",
          at: T,
        },
      ],
      {},
    );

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

    // Neither secret nor handoff requests may ever emit resolve_request.answers payloads.
    expect(resolveBody("sec-1", { [SECRET_QUESTION_ID]: "super-secret" }, d)).toBeNull();
    expect(resolveBody("ho-1", { [HANDOFF_QUESTION_ID]: "done" }, d)).toBeNull();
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

  it("docks item-less computer_use.request, generic approvals, and empty-options approval items as live approvals", () => {
    const emptyOptsItem = item("t", "r1", "it-empty", T, {
      type: "approval_request",
      requestId: "req-empty-opts",
      requestKind: "permission",
      prompt: "Allow action?",
      options: [],
    });
    const codeCellMeta = {
      cellId: "cell-99",
      lineageId: "lin-99",
      blockedStep: 1,
      blockedPath: "computer_use.request",
      blockedLine: 3,
      blockedArgsSummary: '{"apps":["com.apple.calculator"]}',
      scriptBlobId: "blob-cua-99",
    };

    const d = dockRequests(
      [
        {
          requestId: "req_calc_1",
          runId: null,
          itemId: null,
          kind: "approval",
          summary: "Allow computer use for com.apple.calculator: Open Calculator and compute 2+2",
          context: "Requested computer use for apps: com.apple.calculator.\nPurpose: Open Calculator and compute 2+2",
          at: T,
        },
        {
          requestId: "req_cua_generic",
          runId: null,
          itemId: null,
          kind: "approval",
          summary: "Allow computer use: Inspect front dialog",
          context: "Requested computer use for this thread.\nPurpose: Inspect front dialog",
          at: T,
        },
        {
          requestId: "req_generic_approval",
          runId: null,
          itemId: null,
          kind: "approval",
          summary: "Approve deploying release candidate?",
          context: "Targets staging cluster.",
          at: T,
        },
        {
          requestId: "req-empty-opts",
          runId: "r1",
          itemId: "it-empty",
          kind: "approval",
          summary: "Allow action?",
          at: T,
        },
        {
          requestId: "req_cua_codecell",
          runId: null,
          itemId: null,
          kind: "approval",
          summary: "Allow computer use for com.apple.calculator: Scripted step",
          context: "Requested computer use for apps: com.apple.calculator.\nPurpose: Scripted step",
          codeCellApproval: codeCellMeta,
          at: T,
        },
      ],
      { "req-empty-opts": emptyOptsItem },
    );

    expect(d.unloaded.size).toBe(0);
    expect(d.userInputs).toHaveLength(0);
    expect(d.approvals.map((a) => a.requestId)).toEqual([
      "req_calc_1",
      "req_cua_generic",
      "req_generic_approval",
      "req-empty-opts",
      "req_cua_codecell",
    ]);

    // Bundle ID com.apple.calculator must classify as desktop app (not browser site) and send acceptForSession.
    expect(d.computerUseApprovals.get("req_calc_1")).toMatchObject({
      category: "app",
      target: "com.apple.calculator",
      allowAlways: true,
      acceptAlwaysDecision: "acceptForSession",
    });
    expect(d.computerUseApprovals.get("req_cua_generic")).toMatchObject({
      category: "app",
      target: "Desktop",
      allowAlways: true,
      acceptAlwaysDecision: "acceptForSession",
    });
    // Generic approval and empty-options approval both receive explicit Approve / Decline choices.
    expect(d.approvals[2]!.options!.map((o) => o.decision)).toContain("accept");
    expect(d.approvals[2]!.options!.map((o) => o.decision)).toContain("decline");
    expect(d.approvals[3]!.options!.map((o) => o.decision)).toContain("accept");
    expect(d.approvals[3]!.options!.map((o) => o.decision)).toContain("decline");
    // Code Mode approval must strip session/always even for CUA requests.
    expect(d.computerUseApprovals.get("req_cua_codecell")).toMatchObject({
      target: "com.apple.calculator",
      allowAlways: false,
    });
    expect(d.approvals[4]!.options!.map((o) => o.decision)).toEqual(["cancel", "decline", "accept"]);
  });
});
