import { EnvironmentId } from "@goat/contracts";
import { describe, expect, it } from "vite-plus/test";

import { pullRequestPanelContext } from "./pullRequestDetail.logic";

describe("pullRequestPanelContext case-insensitive repository match", () => {
  const surface = (number: number, overrides?: { repository?: string }) => ({
    kind: "pull-request" as const,
    id: `pr:${number}`,
    environmentId: EnvironmentId.make("env-a"),
    projectId: "proj-a",
    provider: "github" as const,
    repository: overrides?.repository ?? "goat-si/goat",
    number,
    url: `https://github.com/${overrides?.repository ?? "goat-si/goat"}/pull/${number}`,
  });

  it("matches a thread's own PR when repository casing differs", () => {
    const legacy = {
      projectId: "proj-a",
      repository: "goat-si/goat",
      number: 3,
      url: "https://github.com/goat-si/goat/pull/3",
    };
    const mixedCaseLegacy = {
      ...legacy,
      repository: "Goat-Si/Goat",
    };
    expect(
      pullRequestPanelContext(
        { projectId: "proj-a", linkedPullRequest: legacy },
        surface(3, { repository: "Goat-Si/Goat" }),
      ),
    ).toBe("thread");
    expect(
      pullRequestPanelContext(
        { projectId: "proj-a", branchPullRequest: mixedCaseLegacy },
        surface(3),
      ),
    ).toBe("thread");
  });
});
