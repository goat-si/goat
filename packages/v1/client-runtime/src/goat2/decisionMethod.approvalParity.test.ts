import { describe, expect, it } from "@effect/vitest";
import type { DecisionItem as Goat2DecisionItem } from "@goat2/contracts-rs";
import { projectGoat2DecisionItem } from "./decisionMethod.ts";

function basePendingDecision(overrides: Partial<Goat2DecisionItem> = {}): Goat2DecisionItem {
  return {
    id: "pending:thr-1:req-1",
    source: "pending_request",
    kind: "approval",
    counted: true,
    from: { threadId: "thr-1", threadTitle: "Thread 1" },
    title: "Approve tool call",
    context: "",
    options: [],
    recommended: null,
    expiresAt: null,
    status: "open",
    answer: null,
    answeredBy: null,
    createdAt: "2026-12-06T00:00:00.000Z",
    updatedAt: "2026-12-06T00:00:00.000Z",
    humanRequired: true,
    pending: {
      threadId: "thr-1",
      requestId: "req-1",
      questions: [],
      approval: { kind: "command", prompt: "Run command" },
    },
    ...overrides,
  };
}

describe("decisionMethod approval parity (R3B-P1-5)", () => {
  it("projects RequestKind::Signin with Continue / Cancel options and pending.approval metadata", () => {
    const projected = projectGoat2DecisionItem(
      basePendingDecision({
        kind: "signin",
        title: "Sign in to GitHub",
        context: "Re-authenticate to continue",
        options: [],
        pending: {
          threadId: "thr-1",
          requestId: "req-signin-1",
          questions: [],
        },
      }),
      "env-1",
    );

    expect(projected).not.toBeNull();
    expect(projected?.options).toEqual([
      { id: "accept", label: "Continue", consequence: "" },
      { id: "cancel", label: "Cancel", consequence: "" },
    ]);
    expect(projected?.pending?.approval).toEqual({
      kind: "permission",
      prompt: "Re-authenticate to continue",
    });
  });

  it("strips acceptForSession/acceptAlways on codeCellApproval and single-call approvals", () => {
    const withMeta = projectGoat2DecisionItem(
      {
        ...basePendingDecision({
          options: [
            { id: "accept", label: "Allow once", consequence: "" },
            { id: "acceptForSession", label: "Allow session", consequence: "" },
            { id: "decline", label: "Decline", consequence: "" },
          ],
        }),
        codeCellApproval: { lineageId: "lin-1", stepIndex: 0 },
      } as Goat2DecisionItem,
      "env-1",
    );
    expect(withMeta?.options.map((o) => o.id)).toEqual(["accept", "decline"]);

    const fromSingleCallContext = projectGoat2DecisionItem(
      basePendingDecision({
        context: "Run shell command. Approve: this exact single call only. Decline: not in this run.",
        options: [],
      }),
      "env-1",
    );
    expect(fromSingleCallContext?.options).toEqual([
      { id: "accept", label: "Allow once", consequence: "" },
      { id: "decline", label: "Decline", consequence: "" },
    ]);
  });

  it("projects CUA human-pause and permission asks without session grant options", () => {
    const paused = projectGoat2DecisionItem(
      basePendingDecision({
        title: "Paused, you used the screen",
        pending: {
          threadId: "thr-1",
          requestId: "cua_pause_1",
          questions: [],
          approval: { kind: "permission", prompt: "Paused, you used the screen" },
        },
      }),
      "env-1",
    );
    expect(paused?.options).toEqual([
      { id: "accept", label: "Resume", consequence: "" },
      { id: "decline", label: "Keep paused", consequence: "" },
    ]);

    const perm = projectGoat2DecisionItem(
      basePendingDecision({
        kind: "computer_use_permission",
        title: "Accessibility permission needed",
        pending: {
          threadId: "thr-1",
          requestId: "cua_perm_1",
          questions: [],
          approval: { kind: "permission", prompt: "Enable Accessibility" },
        },
      }),
      "env-1",
    );
    expect(perm?.options).toEqual([
      { id: "accept", label: "Check again", consequence: "" },
      { id: "cancel", label: "Not now", consequence: "" },
    ]);
  });
});
