import { describe, expect, it } from "vite-plus/test";
import { GOAT2_PHONE_PR_READ_METHOD_SCOPES } from "./phonePolicy.ts";

describe("PR read scopes", () => {
  it("maps each served PR read to orchestration:read", () => {
    for (const method of ["pullRequests.activity", "pullRequests.diff", "pullRequests.diffFileContents", "pullRequests.linkedThreads"]) {
      expect(GOAT2_PHONE_PR_READ_METHOD_SCOPES.get(method)).toBe("orchestration:read");
    }
  });
});

it("maps PR mutations to source-control:write and candidate reads to orchestration:read", async () => {
  const { GOAT2_PHONE_PR_WRITE_METHOD_SCOPES, GOAT2_PHONE_PR_READ_METHOD_SCOPES } = await import("./phonePolicy.ts");
  for (const method of ["runAction", "update", "comment", "updateComment", "submitReview", "replyToThread", "setThreadResolution", "setReaction", "requestReviewers", "setLabels"]) {
    expect(GOAT2_PHONE_PR_WRITE_METHOD_SCOPES.get(`pullRequests.${method}`)).toBe("source-control:write");
  }
  for (const method of ["reviewerCandidates", "labelCandidates"]) {
    expect(GOAT2_PHONE_PR_READ_METHOD_SCOPES.get(`pullRequests.${method}`)).toBe("orchestration:read");
  }
});
