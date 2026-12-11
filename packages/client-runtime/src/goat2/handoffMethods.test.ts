import { describe, expect, it } from "@effect/vitest";
import { ThreadId, TurnItemId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import {
  answerGoat2SecretRequest,
  openGoat2Handoff,
  respondGoat2Handoff,
} from "./handoffMethods.ts";
import {
  encodeRemoteMachineThreadId,
  rememberRemoteMachine,
} from "./remoteThreadIdentity.ts";
import { recordGoat2OpenRequest, type Goat2Wire } from "./threadRegistry.ts";
import {
  applyThreadEvents,
  emptyThreadState,
  projectGoat2Thread,
} from "./threadProjection.ts";
import { derivePendingThreadRequests } from "../state/threadRequests.ts";

function makeFakeWire(
  commands: Array<Record<string, unknown>>,
  options?: { readonly remoteSecretAnswers?: boolean },
): Goat2Wire {
  return {
    hello: Effect.succeed({
      environmentId: "env-local",
      hello: {
        capabilities: ["secret_requests", "handoffs"],
      },
    }),
    remoteSecretAnswers: () => options?.remoteSecretAnswers ?? true,
    command: (body: Record<string, unknown>) =>
      Effect.sync(() => {
        commands.push(body);
        return {};
      }),
  } as unknown as Goat2Wire;
}

describe("handoffMethods remote machine routing & desktop/browser targets (U4)", () => {
  it("forwards decoded threadId + machine via wireThread for remote answerSecretRequest, openHandoff, and respondHandoff", async () => {
    const commands: Array<Record<string, unknown>> = [];
    const wire = makeFakeWire(commands);
    const machine = { nodeId: "node-mac-studio", name: "Mac Studio" };
    rememberRemoteMachine(wire, machine);
    const scopedThreadId = ThreadId.make(
      encodeRemoteMachineThreadId("node-mac-studio", "raw-thread-42"),
    );

    recordGoat2OpenRequest(wire, scopedThreadId, {
      requestId: "req-handoff-desktop",
      runId: "run-1",
      itemId: null,
      kind: "handoff",
      summary: "Finish 2FA on desktop",
      context: "Approve the prompt in System Settings",
      handoff: {
        target: { kind: "desktop", controlId: "ctrl-1" },
        title: "Finish a step on this computer",
        location: "The computer this environment runs on",
      },
    } as never);

    recordGoat2OpenRequest(wire, scopedThreadId, {
      requestId: "req-handoff-browser",
      runId: "run-1",
      itemId: null,
      kind: "handoff",
      summary: "Complete CAPTCHA in browser",
      context: "Solve challenge in browser tab",
      handoff: {
        target: { kind: "browser", tabId: "tab-9" },
        title: "Finish a step in the browser",
        location: "The agent's browser tab",
      },
    } as never);

    await Effect.runPromise(
      answerGoat2SecretRequest(wire, {
        threadId: scopedThreadId,
        turnItemId: TurnItemId.make("req-secret-1"),
        answer: { type: "save", secret: "otp-123456" },
      }),
    );

    const openedDesktop = await Effect.runPromise(
      openGoat2Handoff(wire, {
        threadId: scopedThreadId,
        handoffId: TurnItemId.make("req-handoff-desktop"),
      }),
    );

    const respondedBrowser = await Effect.runPromise(
      respondGoat2Handoff(wire, {
        threadId: scopedThreadId,
        handoffId: TurnItemId.make("req-handoff-browser"),
        action: "completed",
      }),
    );

    expect(commands).toEqual([
      {
        type: "answer_secret_request",
        threadId: "raw-thread-42",
        machine,
        requestId: "req-secret-1",
        answer: { type: "save", secret: "otp-123456" },
      },
      {
        type: "handoff_take_over",
        threadId: "raw-thread-42",
        machine,
        requestId: "req-handoff-desktop",
      },
      {
        type: "resolve_request",
        threadId: "raw-thread-42",
        machine,
        requestId: "req-handoff-browser",
        outcome: "accept",
      },
    ]);

    expect(openedDesktop.handoff.computerUseForeground?.target).toBe("desktop");
    expect(respondedBrowser.computerUseForeground).toBeUndefined();
  });

  it("projects RequestKind::Signin (auth_refresh) and secret/handoff cards into pending thread requests instead of dropping or misclassifying them", () => {
    const state = applyThreadEvents(emptyThreadState("thread-signin"), "thread-signin", [
      {
        v: 1,
        seq: 1,
        at: "2026-12-06T00:00:00.000Z",
        type: "request.opened",
        requestId: "req-signin-1",
        runId: null,
        itemId: null,
        kind: "signin",
        summary: "Sign in to GitHub to continue",
        context: "OAuth token expired",
      } as never,
      {
        v: 1,
        seq: 2,
        at: "2026-12-06T00:00:01.000Z",
        type: "request.opened",
        requestId: "req-secret-1",
        runId: null,
        itemId: null,
        kind: "secret",
        summary: "API token",
        context: "Needed for deploy",
        secret: { label: "Deploy API token", reason: "Needed for deploy", kind: "secret" },
      } as never,
      {
        v: 1,
        seq: 3,
        at: "2026-12-06T00:00:02.000Z",
        type: "request.opened",
        requestId: "req-handoff-1",
        runId: null,
        itemId: null,
        kind: "handoff",
        summary: "Finish desktop step",
        context: "Confirm OS prompt",
        handoff: {
          target: { kind: "desktop", controlId: "ctrl-2" },
          title: "Finish a step on this computer",
          location: "Desktop",
        },
      } as never,
    ]);

    const projection = projectGoat2Thread(state, { environmentId: "env-local" });
    const pending = derivePendingThreadRequests(projection);

    const signinApproval = pending.approvals.find((a) => String(a.requestId) === "req-signin-1");
    expect(signinApproval).toBeDefined();
    expect(signinApproval?.appName).toBe("Sign in");
    expect(signinApproval?.detail).toContain("Sign in to GitHub");

    // Secret & handoff must NOT be misclassified into generic approvals; they surface in secrets & handoffs!
    expect(pending.approvals.some((a) => String(a.requestId) === "req-secret-1")).toBe(false);
    expect(pending.approvals.some((a) => String(a.requestId) === "req-handoff-1")).toBe(false);
    expect(pending.secrets?.map((s) => String(s.id))).toEqual(["req-secret-1"]);
    expect(pending.handoffs?.map((h) => String(h.handoffId))).toEqual(["req-handoff-1"]);
    expect(pending.handoffs?.[0]?.computerUseForeground?.target).toBe("desktop");
  });
});
