import { describe, expect, it } from "vite-plus/test";
import { clientRpcRequiredScopes, ThreadId, WS_METHODS } from "@goat2/contracts";
import { GOAT2_PHONE_PR_READ_METHOD_SCOPES, GOAT2_PHONE_PR_WRITE_METHOD_SCOPES, goat2PhonePrCheckoutScopes } from "./phonePolicy.ts";

describe("PR read scopes", () => {
  it("maps each served PR read to orchestration:read", () => {
    for (const method of ["pullRequests.filesViewed", "pullRequests.activity", "pullRequests.diff", "pullRequests.diffFileContents", "pullRequests.linkedThreads"]) {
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
it("maps PR mutations to source-control:write and candidate reads to orchestration:read", async () => {
  const { GOAT2_PHONE_PR_WRITE_METHOD_SCOPES, GOAT2_PHONE_PR_READ_METHOD_SCOPES } = await import("./phonePolicy.ts");
  for (const method of ["setFilesViewed", "runAction", "update", "comment", "updateComment", "submitReview", "replyToThread", "setThreadResolution", "setReaction", "requestReviewers", "setLabels"]) {
    expect(GOAT2_PHONE_PR_WRITE_METHOD_SCOPES.get(`pullRequests.${method}`)).toBe("source-control:write");
  }
  for (const method of ["reviewerCandidates", "labelCandidates"]) {
    expect(GOAT2_PHONE_PR_READ_METHOD_SCOPES.get(`pullRequests.${method}`)).toBe("orchestration:read");
  }
});
