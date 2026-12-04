import { describe, expect, it } from "vite-plus/test";
import { GOAT2_PHONE_PR_READ_METHOD_SCOPES } from "./phonePolicy.ts";

describe("PR read scopes", () => {
  it("maps each served PR read to orchestration:read", () => {
    for (const method of ["pullRequests.activity", "pullRequests.diff", "pullRequests.diffFileContents", "pullRequests.linkedThreads"]) {
      expect(GOAT2_PHONE_PR_READ_METHOD_SCOPES.get(method)).toBe("orchestration:read");
    }
  });
});
