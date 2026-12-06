import { describe, expect, it } from "vite-plus/test";
import {
  EnvironmentId,
  RuntimeRequestId,
  ThreadId,
  type DecisionFeed,
} from "@goat/contracts";
import { encodeRemoteMachineThreadId } from "../../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity";
import type { PendingApproval } from "../../lib/threadActivity";
import { constrainApprovalWithFeed } from "./approvalFeedConstraints";

function makeApproval(overrides: Partial<PendingApproval> = {}): PendingApproval {
  return {
    requestId: RuntimeRequestId.make("req-1"),
    requestKind: "command",
    createdAt: "2026-12-06T00:00:00.000Z",
    responseCapability: "live",
    ...overrides,
  };
}

function makeFeed(
  items: DecisionFeed["items"],
): DecisionFeed {
  return { items };
}

describe("constrainApprovalWithFeed (R3B-P1-5)", () => {
  it("propagates single-call codeCellApproval constraints from SubscribeInbox before thread hydration", () => {
    const feed = makeFeed([
      {
        id: "pending:thr-1:req-code-1",
        source: "pending_request",
        from: { environmentId: EnvironmentId.make("env-1"), threadId: ThreadId.make("thr-1") },
        title: "Run code cell command",
        context: "Approve: this exact single call only.",
        options: [
          { id: "accept", label: "Allow once", consequence: "" },
          { id: "decline", label: "Decline", consequence: "" },
        ],
        recommended: null,
        requiredProfile: "person",
        expiresAt: null,
        status: "open",
        answer: null,
        answeredBy: null,
        createdAt: "2026-12-06T00:00:00.000Z",
        updatedAt: "2026-12-06T00:00:00.000Z",
        humanRequired: true,
        pending: {
          threadId: ThreadId.make("thr-1"),
          requestId: RuntimeRequestId.make("req-code-1"),
          questions: [],
          approval: { kind: "command", prompt: "Run command" },
        },
      },
    ]);

    const unconstrained = makeApproval({
      requestId: RuntimeRequestId.make("req-code-1"),
      options: undefined,
    });
    const constrained = constrainApprovalWithFeed(unconstrained, "thr-1", feed);
    expect(constrained.options).toEqual([
      { decision: "accept", label: "Allow once" },
      { decision: "decline", label: "Decline" },
    ]);
    // Idempotent: re-applying returns the exact same object reference.
    expect(constrainApprovalWithFeed(constrained, "thr-1", feed)).toBe(constrained);

    // Also strips acceptForSession when approval carried unconstrained options.
    const withSession = makeApproval({
      requestId: RuntimeRequestId.make("req-code-1"),
      options: [
        { decision: "accept", label: "Allow once" },
        { decision: "acceptForSession", label: "Allow session" },
        { decision: "decline", label: "Decline" },
      ],
    });
    expect(constrainApprovalWithFeed(withSession, "thr-1", feed).options).toEqual([
      { decision: "accept", label: "Allow once" },
      { decision: "decline", label: "Decline" },
    ]);
  });

  it("propagates RequestKind::Signin Continue/Cancel options and Sign in appName including remote threads", () => {
    const feed = makeFeed([
      {
        id: "pending:thr-remote-9:req-signin-1",
        source: "pending_request",
        from: {
          environmentId: EnvironmentId.make("env-1"),
          host: "node-mac-2",
          threadId: ThreadId.make("thr-remote-9"),
        },
        title: "Sign in to GitHub",
        context: "Re-authenticate",
        options: [
          { id: "accept", label: "Continue", consequence: "" },
          { id: "cancel", label: "Cancel", consequence: "" },
        ],
        recommended: null,
        requiredProfile: "person",
        expiresAt: null,
        status: "open",
        answer: null,
        answeredBy: null,
        createdAt: "2026-12-06T00:00:00.000Z",
        updatedAt: "2026-12-06T00:00:00.000Z",
        humanRequired: true,
        pending: {
          threadId: ThreadId.make("thr-remote-9"),
          requestId: RuntimeRequestId.make("req-signin-1"),
          questions: [],
          approval: { kind: "permission", prompt: "Re-authenticate" },
        },
      },
    ]);

    const remoteThreadId = encodeRemoteMachineThreadId("node-mac-2", "thr-remote-9");
    const constrained = constrainApprovalWithFeed(
      makeApproval({ requestId: RuntimeRequestId.make("req-signin-1"), requestKind: "permission" }),
      remoteThreadId,
      feed,
    );
    expect(constrained.appName).toBe("Sign in");
    expect(constrained.options).toEqual([
      { decision: "accept", label: "Continue" },
      { decision: "cancel", label: "Cancel" },
    ]);
    expect(constrainApprovalWithFeed(constrained, remoteThreadId, feed)).toBe(constrained);

    // Cross-machine mismatch must NOT apply constraints from another host (R4B-P2-2).
    const otherRemoteThreadId = encodeRemoteMachineThreadId("node-other", "thr-remote-9");
    const otherApproval = makeApproval({
      requestId: RuntimeRequestId.make("req-signin-1"),
      requestKind: "permission",
    });
    expect(constrainApprovalWithFeed(otherApproval, otherRemoteThreadId, feed)).toBe(otherApproval);
    // Remote feed item must NOT match a local thread with the same bare threadId.
    expect(constrainApprovalWithFeed(otherApproval, "thr-remote-9", feed)).toBe(otherApproval);
  });
});
