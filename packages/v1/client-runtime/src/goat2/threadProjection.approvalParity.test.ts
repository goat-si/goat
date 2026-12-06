import type { LogLine } from "@goat2/contracts-rs";
import { describe, expect, it } from "vite-plus/test";
import { derivePendingThreadRequests } from "../state/threadRequests.ts";
import { applyThreadEvent, emptyThreadState, projectGoat2Thread } from "./threadProjection.ts";

const at = (s: number) => new Date(Date.UTC(2026, 11, 6, 12, 0, s)).toISOString();
const base = (seq: number) => ({ v: 1, seq, at: at(seq) });

function feed(lines: ReadonlyArray<LogLine>) {
  let state = emptyThreadState("t-approval-parity");
  for (const line of lines) {
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "sub-1",
      threadId: "t-approval-parity",
      line,
    });
  }
  return state;
}

const CODE_CELL_META = {
  cellId: "cell-1",
  lineageId: "lin-1",
  blockedStep: 2,
  blockedPath: "goat_run",
  completedSteps: [],
};

describe("Mobile approval projection parity (B-F10)", () => {
  it("strips acceptForSession/acceptAlways on codeCellApproval across synthetic, inline item, and item.completed paths", () => {
    const state = feed([
      // 1. Synthetic (itemId: null) codeCellApproval
      {
        ...base(1),
        type: "request.opened",
        requestId: "req-code-synth",
        runId: null,
        itemId: null,
        kind: "approval",
        summary: "Run shell step in code cell",
        context: "Step 2 executes git push",
        codeCellApproval: CODE_CELL_META,
      },
      // 2. Inline item codeCellApproval whose engine options include acceptForSession & acceptAlways
      {
        ...base(2),
        type: "request.opened",
        requestId: "req-code-inline",
        runId: null,
        itemId: "item-code-inline",
        kind: "approval",
        summary: "Approve code cell tool call",
        codeCellApproval: CODE_CELL_META,
        item: {
          id: "item-code-inline",
          threadId: "t-approval-parity",
          runId: null,
          ordinal: 1,
          status: "waiting",
          updatedAt: at(2),
          type: "approval_request",
          requestId: "req-code-inline",
          requestKind: "command",
          prompt: "git push origin main",
          options: [
            { decision: "accept", label: "Allow once" },
            { decision: "acceptForSession", label: "Allow session" },
            { decision: "acceptAlways", label: "Always allow" },
            { decision: "decline", label: "Decline" },
          ],
        },
      },
      // 3. item.completed codeCellApproval inside a run
      {
        ...base(3),
        type: "run.started",
        runId: "run-1",
        inputIds: ["in-1"],
      },
      {
        ...base(4),
        type: "item.completed",
        runId: "run-1",
        item: {
          id: "item-code-completed",
          threadId: "t-approval-parity",
          runId: "run-1",
          ordinal: 2,
          status: "waiting",
          updatedAt: at(4),
          type: "approval_request",
          requestId: "req-code-completed",
          requestKind: "command",
          prompt: "npm publish",
          options: [
            { decision: "accept", label: "Allow once" },
            { decision: "acceptForSession", label: "Allow session" },
            { decision: "decline", label: "Decline" },
          ],
        },
      },
      {
        ...base(5),
        type: "request.opened",
        requestId: "req-code-completed",
        runId: "run-1",
        itemId: "item-code-completed",
        kind: "approval",
        summary: "Approve publish step",
        codeCellApproval: CODE_CELL_META,
      },
    ] as unknown as LogLine[]);

    const pending = derivePendingThreadRequests(projectGoat2Thread(state));
    for (const id of ["req-code-synth", "req-code-inline", "req-code-completed"]) {
      const approval = pending.approvals.find((a) => String(a.requestId) === id);
      expect(approval, `expected approval ${id}`).toBeDefined();
      expect(approval?.options, `expected explicit single-call options for ${id}`).toBeDefined();
      const decisions = approval?.options?.map((o) => o.decision) ?? [];
      expect(decisions).toEqual(["accept", "decline"]);
      expect(decisions).not.toContain("acceptForSession");
      expect(decisions).not.toContain("acceptAlways");
    }
  });

  it("projects RequestKind::Signin with Continue / Cancel options instead of default Allow session / Decline", () => {
    const state = feed([
      {
        ...base(1),
        type: "request.opened",
        requestId: "req-signin-1",
        runId: null,
        itemId: null,
        kind: "signin",
        summary: "Sign in to GitHub to continue",
        context: "OAuth session expired",
      },
    ] as unknown as LogLine[]);

    const pending = derivePendingThreadRequests(projectGoat2Thread(state));
    const signin = pending.approvals.find((a) => String(a.requestId) === "req-signin-1");
    expect(signin).toBeDefined();
    expect(signin?.appName).toBe("Sign in");
    expect(signin?.detail).toBe("Sign in to GitHub to continue");
    expect(signin?.reason).toBe("OAuth session expired");
    expect(signin?.options).toEqual([
      { decision: "accept", label: "Continue" },
      { decision: "cancel", label: "Cancel" },
    ]);
  });

  it("projects CUA computerUseApp, sensitive action, cua_ resume, and cua_ permission asks with accurate options and context", () => {
    const state = feed([
      // 1. Standard CUA app approval
      {
        ...base(1),
        type: "request.opened",
        requestId: "cua_app_1",
        runId: null,
        itemId: null,
        kind: "approval",
        summary: "Allow computer use for Safari",
        context: "Inspect active tab layout",
        computerUseApp: { app: "Safari" },
      },
      // 2. CUA app approval inside codeCellApproval (must be single-call only)
      {
        ...base(2),
        type: "request.opened",
        requestId: "cua_app_code_1",
        runId: null,
        itemId: null,
        kind: "approval",
        summary: "Allow computer use for Finder",
        computerUseApp: { app: "Finder" },
        codeCellApproval: CODE_CELL_META,
      },
      // 3. CUA sensitive action item without explicit options (must NOT over-grant session)
      {
        ...base(3),
        type: "request.opened",
        requestId: "cua_sensitive_1",
        runId: null,
        itemId: "item-cua-sensitive",
        kind: "approval",
        summary: "Confirm purchase checkout",
        context: "Clicks Pay now",
        item: {
          id: "item-cua-sensitive",
          threadId: "t-approval-parity",
          runId: null,
          ordinal: 3,
          status: "waiting",
          updatedAt: at(3),
          type: "approval_request",
          requestId: "cua_sensitive_1",
          requestKind: "computer_use_sensitive",
          prompt: "Click Pay now in Safari",
          reason: "Completes purchase",
        },
      },
      // 4. CUA human-input pause resume ask
      {
        ...base(4),
        type: "request.opened",
        requestId: "cua_pause_1",
        runId: null,
        itemId: null,
        kind: "approval",
        summary: "Paused, you used the screen",
        context: "GOAT stopped sending input to apps when you used the mouse or keyboard.",
      },
      // 5. CUA permission ask with cua_ requestId
      {
        ...base(5),
        type: "request.opened",
        requestId: "cua_perm_1",
        runId: null,
        itemId: null,
        kind: "approval",
        summary: "Accessibility and Screen Recording permissions required",
        context: "Enable GOAT in System Settings > Privacy & Security.",
      },
      // 6. CUA permission ask with unknown kind "computer_use_permission"
      {
        ...base(6),
        type: "request.opened",
        requestId: "cua_perm_kind_1",
        runId: null,
        itemId: null,
        kind: "computer_use_permission",
        summary: "Wayland desktop portal permission required",
        context: "Allow screen sharing in the portal dialog.",
      },
    ] as unknown as LogLine[]);

    const pending = derivePendingThreadRequests(projectGoat2Thread(state));

    const cuaApp = pending.approvals.find((a) => String(a.requestId) === "cua_app_1");
    expect(cuaApp?.appName).toBe("Computer use: Safari");
    expect(cuaApp?.options?.map((o) => o.decision)).toEqual([
      "accept",
      "acceptForSession",
      "decline",
    ]);

    const cuaCode = pending.approvals.find((a) => String(a.requestId) === "cua_app_code_1");
    expect(cuaCode?.appName).toBe("Computer use: Finder");
    expect(cuaCode?.options).toEqual([
      { decision: "accept", label: "Allow once" },
      { decision: "decline", label: "Decline" },
    ]);

    const cuaSensitive = pending.approvals.find((a) => String(a.requestId) === "cua_sensitive_1");
    expect(cuaSensitive?.appName).toContain("Computer use");
    expect(cuaSensitive?.options).toEqual([
      { decision: "accept", label: "Allow once" },
      { decision: "decline", label: "Decline" },
    ]);

    const cuaResume = pending.approvals.find((a) => String(a.requestId) === "cua_pause_1");
    expect(cuaResume?.appName).toBe("Computer use paused");
    expect(cuaResume?.options).toEqual([
      { decision: "accept", label: "Resume" },
      { decision: "decline", label: "Keep paused" },
    ]);

    const cuaPerm = pending.approvals.find((a) => String(a.requestId) === "cua_perm_1");
    expect(cuaPerm?.appName).toBe("Computer use permission");
    expect(cuaPerm?.options).toEqual([
      { decision: "accept", label: "Check again" },
      { decision: "cancel", label: "Not now" },
    ]);

    const cuaPermKind = pending.approvals.find((a) => String(a.requestId) === "cua_perm_kind_1");
    expect(cuaPermKind?.appName).toBe("Computer use permission");
    expect(cuaPermKind?.options).toEqual([
      { decision: "accept", label: "Check again" },
      { decision: "cancel", label: "Not now" },
    ]);
  });
});
