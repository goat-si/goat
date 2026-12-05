import { describe, expect, it } from "vite-plus/test";
import { applyGoat2PullRequestPermissions, commentOnGoat2PullRequest, getGoat2PullRequestLabelCandidates, getGoat2PullRequestPermissions, getGoat2PullRequestReviewerCandidates, replyToGoat2PullRequestThread, requestGoat2PullRequestReviewers, runGoat2PullRequestAction, setGoat2PullRequestLabels, setGoat2PullRequestReaction, setGoat2PullRequestThreadResolution, submitGoat2PullRequestReview, toPullRequestWriteCommand, toV1WriteSummary, updateGoat2PullRequest, updateGoat2PullRequestComment } from "./prMethods.writes.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";
import { recordGoat2ProjectRoot } from "./threadRegistry.ts";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";

describe("GOAT 2 pull request write mapping", () => {
  it("routes a v1 comment to the project and preserves the body", () => {
    expect(toPullRequestWriteCommand("pull_request_comment", "/repo", {
      projectId: "p", repository: "org/repo", number: 7, body: " hello ",
    })).toEqual({ type: "pull_request_comment", cwd: "/repo", pullRequest: { host: "github.com", repository: "org/repo", number: 7 }, input: { body: " hello " } });
  });

  it("preserves an expected account identity for host verification", () => {
    expect(toPullRequestWriteCommand("pull_request_comment", "/repo", {
      projectId: "p", repository: "org/repo", number: 7, body: "hello", expectedAccountId: "expected",
    }).input).toEqual({ body: "hello", expectedAccountId: "expected" });
  });

  it("converts the host summary returned by an action into the v1 shape", () => {
    const result = toV1WriteSummary({ projectId: "p", repository: "org/repo", number: 7 }, {
      host: "github.com", repository: "org/repo", number: 7, url: "https://github.com/org/repo/pull/7",
      state: "merged", title: "Change", headBranch: "feature", baseBranch: "main", isDraft: false,
      updatedAt: null, syncedAt: "2026-12-04T00:00:00Z",
    });
    expect(result.projectId).toBe("p");
    expect(result.provider).toBe("github");
    expect(result.updatedAt).toBe("2026-12-04T00:00:00Z");
  });

  it("sends each write once with a distinct clientRequestId", async () => {
    const host = makeHostDouble();
    let serial = 0;
    await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket, { newId: () => `id-${++serial}` });
      recordGoat2ProjectRoot(wire, "p", "/repo");
      const input = { projectId: "p", repository: "org/repo", number: 7, body: "hello" } as never;
      yield* commentOnGoat2PullRequest(wire, input);
      yield* commentOnGoat2PullRequest(wire, input);
    })));
    const frames = host.sent as unknown as Array<{ type: string; clientRequestId: string }>;
    expect(frames.map((frame) => frame.type)).toEqual(["pull_request_comment", "pull_request_comment"]);
    expect(frames[0]!.clientRequestId).toBeTruthy();
    expect(frames[0]!.clientRequestId).not.toBe(frames[1]!.clientRequestId);
  });

  it("fills the v1 detail with validated capabilities and permissions", () => {
    const raw = { capabilities: { diff: true, comment: true, actions: ["merge"], mergeMethods: ["squash"], search: false,
      review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } },
      viewerPermissions: { actions: ["merge"], comment: true, resolve: false, verdicts: [], requestReviewers: false } };
    const extra = { ...raw, accountId: "42", autoMergeEnabled: true, autoMergeMethod: "squash", workflowApprovalsRequired: 0 };
    const enriched = applyGoat2PullRequestPermissions({ title: "Change" } as never, extra);
    expect(enriched).toMatchObject({ autoMergeEnabled: true, autoMergeMethod: "squash", workflowApprovalsRequired: 0 });
    const disabled = applyGoat2PullRequestPermissions({ title: "Change" } as never, { ...raw, autoMergeEnabled: false, workflowApprovalsRequired: 0 });
    expect(disabled.autoMergeEnabled).toBe(false);
    expect(disabled.workflowApprovalsRequired).toBe(0);
    for (const bad of [{ autoMergeEnabled: null }, { autoMergeMethod: "invalid" }, { workflowApprovalsRequired: -1 }]) {
      expect(() => applyGoat2PullRequestPermissions({} as never, { ...raw, ...bad })).toThrow();
    }

    const detail = applyGoat2PullRequestPermissions({ title: "Change" } as never, raw);
    expect(detail.title).toBe("Change");
    expect(detail.capabilities.actions).toEqual(["merge"]);
    expect(detail.viewerPermissions.comment).toBe(true);
    expect(() => applyGoat2PullRequestPermissions({} as never, { capabilities: {}, viewerPermissions: {} })).toThrow();
  });

  it("routes each mutation to its host command", async () => {
    const host = makeHostDouble();
    await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket, { newId: (() => { let n = 0; return () => `id-${++n}`; })() });
      recordGoat2ProjectRoot(wire, "p", "/repo");
      const base = { projectId: "p", repository: "org/repo", number: 7 };
      yield* runGoat2PullRequestAction(wire, { ...base, action: "close" } as never);
      yield* updateGoat2PullRequest(wire, { ...base, title: "a" } as never);
      yield* commentOnGoat2PullRequest(wire, { ...base, body: "a" } as never);
      yield* updateGoat2PullRequestComment(wire, { ...base, commentId: "c", kind: "issue-comment", body: "a" } as never);
      yield* submitGoat2PullRequestReview(wire, { ...base, verdict: "approve", body: "", comments: [] } as never);
      yield* replyToGoat2PullRequestThread(wire, { ...base, threadId: "t", body: "a" } as never);
      yield* setGoat2PullRequestThreadResolution(wire, { ...base, threadId: "t", resolved: true } as never);
      yield* setGoat2PullRequestReaction(wire, { ...base, content: "heart", reacted: true } as never);
      yield* requestGoat2PullRequestReviewers(wire, { ...base, reviewers: [{ id: "a", kind: "user" }], requested: true } as never);
      yield* setGoat2PullRequestLabels(wire, { ...base, labels: ["a"], applied: true } as never);
    })));
    expect((host.sent as unknown as Array<{ type: string }>).map((frame) => frame.type)).toEqual([
      "pull_request_run_action", "pull_request_update", "pull_request_comment", "pull_request_update_comment",
      "pull_request_submit_review", "pull_request_reply_thread", "pull_request_set_thread_resolution",
      "pull_request_set_reaction", "pull_request_request_reviewers", "pull_request_set_labels",
    ]);
  });

  it("maps reviewer and label candidate replies", async () => {
    const host = makeHostDouble({ command: (frame) => ({ type: "command_result", ok: true,
      value: ((frame as unknown as { type: string }).type === "pull_request_reviewer_candidates"
        ? { pullRequestReviewerCandidates: { candidates: [], truncated: false } }
        : { pullRequestLabelCandidates: { candidates: [], truncated: false } }) as never }) });
    const results = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket, { newId: (() => { let n = 0; return () => `id-${++n}`; })() });
      recordGoat2ProjectRoot(wire, "p", "/repo");
      const ref = { projectId: "p", repository: "org/repo", number: 7 } as never;
      return [yield* getGoat2PullRequestReviewerCandidates(wire, ref), yield* getGoat2PullRequestLabelCandidates(wire, ref)];
    })));
    expect(results).toEqual([{ candidates: [], truncated: false }, { candidates: [], truncated: false }]);
    expect((host.sent as unknown as Array<{ type: string }>).map((frame) => frame.type)).toEqual(["pull_request_reviewer_candidates", "pull_request_label_candidates"]);
  });

  it("reports a lost write outcome without resending", async () => {
    const host = makeHostDouble({ command: () => undefined });
    const error = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket, { newId: (() => { let n = 0; return () => `id-${++n}`; })() });
      recordGoat2ProjectRoot(wire, "p", "/repo");
      const fiber = yield* Effect.forkChild(Effect.flip(commentOnGoat2PullRequest(wire, { projectId: "p", repository: "org/repo", number: 7, body: "hello" } as never)));
      yield* Effect.yieldNow;
      host.drop();
      return yield* Fiber.join(fiber);
    })));
    expect(error.detail).toContain("may have been applied");
    expect(host.sent).toHaveLength(1);
  });

  it("passes the expected account to the capabilities command", async () => {
    const permissions = { capabilities: { diff: true, comment: true, actions: [], mergeMethods: [], search: false,
      review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } },
      viewerPermissions: { actions: [], comment: true, resolve: false, verdicts: [], requestReviewers: false } };
    const host = makeHostDouble({ command: () => ({ type: "command_result", ok: true, value: { pullRequestCapabilities: permissions } as never }) });
    await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket, { newId: (() => { let n = 0; return () => `id-${++n}`; })() });
      recordGoat2ProjectRoot(wire, "p", "/repo");
      yield* getGoat2PullRequestPermissions(wire, { projectId: "p", repository: "org/repo", number: 7, expectedAccountId: "42" } as never, { title: "Change" } as never);
    })));
    expect((host.sent[0] as unknown as { expectedAccountId: string }).expectedAccountId).toBe("42");
  });
});

it("does not retry a host unknown-outcome response", async () => {
  const host = makeHostDouble({ command: () => ({ type: "command_result", ok: false, error: {
    code: "unknown_outcome", reason: "unknown_outcome", message: "Check the pull request before trying again.", retryable: false,
  } }) });
  const error = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const wire = yield* makeGoat2Wire(host.socket);
    recordGoat2ProjectRoot(wire, "p", "/repo");
    return yield* Effect.flip(commentOnGoat2PullRequest(wire, { projectId: "p", repository: "org/repo", number: 7, body: "hello" } as never));
  })));
  expect(error).toMatchObject({ retryable: false });
  expect(error.detail).toContain("Check the pull request");
  expect(host.sent).toHaveLength(1);
});
