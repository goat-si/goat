import { describe, expect, it } from "vite-plus/test";
import { clientRpcRequiredScopes, ThreadId, WS_METHODS } from "@goat/contracts";
import { GOAT2_PHONE_PR_READ_METHOD_SCOPES, GOAT2_PHONE_PR_WRITE_METHOD_SCOPES, goat2PhonePrCheckoutScopes } from "./phonePolicy.ts";

describe("PR read scopes", () => {
  it("maps each served PR read to orchestration:read", () => {
    for (const method of ["pullRequests.activity", "pullRequests.diff", "pullRequests.diffFileContents", "pullRequests.linkedThreads"]) {
      expect(GOAT2_PHONE_PR_READ_METHOD_SCOPES.get(method)).toBe("orchestration:read");
    }
  });
});

it("mirrors v1's extra thread-operation scope for worktree checkout", () => {
  for (const input of [{ cwd: "/repo", reference: "7", mode: "local" as const, threadId: ThreadId.make("t") }, { cwd: "/repo", reference: "7", mode: "worktree" as const }, { cwd: "/repo", reference: "7", mode: "worktree" as const, threadId: ThreadId.make("t") }]) {
    expect(goat2PhonePrCheckoutScopes(input)).toEqual(clientRpcRequiredScopes(WS_METHODS.gitPreparePullRequestThread, input));
  }
});

it("requires source-control write for PR checkout", () => {
  expect(clientRpcRequiredScopes(WS_METHODS.gitPreparePullRequestThread, { cwd: "/repo", reference: "7", mode: "local" })).toContain(GOAT2_PHONE_PR_WRITE_METHOD_SCOPES.get(WS_METHODS.gitPreparePullRequestThread));
});
