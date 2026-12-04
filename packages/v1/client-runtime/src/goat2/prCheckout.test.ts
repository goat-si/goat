import { expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";
import { prepareGoat2PullRequestThread } from "./prCheckout.ts";

it("forwards checkout arguments and returns the host result", async () => {
  const expected = { pullRequest: { number: 7, title: "Fix", url: "https://example.test/pull/7", baseBranch: "main", headBranch: "fix", state: "open" }, branch: "fix", worktreePath: "/worktree", isOnPullRequestHead: true };
  let sent: unknown;
  const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const host = makeHostDouble({ command: () => undefined, onSend: (frame, { push }) => {
      if (frame.type === "git_prepare_pull_request_thread") { sent = frame; push({ type: "command_result", reqId: frame.reqId, ok: true, value: { gitPreparePullRequestThread: expected } }); }
    } });
    const wire = yield* makeGoat2Wire(host.socket); yield* wire.hello;
    return yield* prepareGoat2PullRequestThread(wire, { cwd: "/repo", reference: "7", mode: "worktree" });
  })));
  expect(result).toEqual(expected);
  expect(sent).toMatchObject({ type: "git_prepare_pull_request_thread", cwd: "/repo", reference: "7", mode: "worktree" });
});

it("shows recovery instructions when a checkout is partial", async () => {
  const error = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const host = makeHostDouble({ command: (frame) => frame.type === "git_prepare_pull_request_thread" ? { type: "command_result", ok: false, error: { code: "failed_precondition", reason: "partial_checkout", message: "Checkout needs attention. Inspect the created worktree.", retryable: false, details: { partial: true, recovery: ["Inspect the created worktree."] } } } : undefined });
    const wire = yield* makeGoat2Wire(host.socket); yield* wire.hello;
    return yield* Effect.flip(prepareGoat2PullRequestThread(wire, { cwd: "/repo", reference: "7", mode: "local" }));
  })));
  expect(error.detail).toContain("Inspect the created worktree.");
});
