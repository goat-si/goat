import { describe, expect, it } from "vitest";
import { threadPullRequestLinkMode } from "./threadPullRequestCompatibility.ts";

describe("thread pull request capability negotiation", () => {
  it.each([undefined, null, {}, { threadPullRequests: false, threadPullRequestLinking: false }])(
    "does not offer linking when it is unadvertised: %j",
    (capabilities) => {
      expect(threadPullRequestLinkMode(capabilities)).toBe("unsupported");
    },
  );

  it("prefers several links over the older single link", () => {
    expect(threadPullRequestLinkMode({ threadPullRequestLinking: true })).toBe("single");
    expect(threadPullRequestLinkMode({ threadPullRequests: true, threadPullRequestLinking: true })).toBe("multiple");
  });
});
