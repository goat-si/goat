import { describe, expect, it } from "vitest";
import { builtInSourceControlDefinitions as registry } from "./registry.ts";

describe("built-in forge registry", () => {
  it("preserves provider metadata and display order", () => {
    expect(registry.definitions.map(({ kind, label, changeRequest, publicHost, icon, changeRequestActions }) => [kind, label, changeRequest.shortLabel, publicHost, icon !== null, changeRequestActions.size > 0])).toEqual([
      ["github", "GitHub", "PR", "github.com", true, true],
      ["cursor-origin", "Cursor Origin", "PR", "origin.cursor.com", true, true],
      ["gitlab", "GitLab", "MR", "gitlab.com", true, true],
      ["gitcafe", "GitCafe", "PR", "git.cafe", true, true],
      ["forgejo", "Forgejo", "PR", "codeberg.org", true, true],
      ["bitbucket", "Bitbucket", "PR", "bitbucket.org", true, true],
      ["azure-devops", "Azure DevOps", "PR", null, true, true],
    ]);
  });
  it.each([
    ["github", "a PR", "pull request", "pull requests", "approve-workflows,close,delete-branch,disable-auto-merge,draft,enable-auto-merge,merge,ready,reopen,revert,update-branch"],
    ["cursor-origin", "a PR", "pull request", "pull requests", "close,draft,merge,ready,reopen"],
    ["gitlab", "an MR", "merge request", "merge requests", "close,disable-auto-merge,draft,enable-auto-merge,merge,ready,reopen,revert,update-branch"],
    ["gitcafe", "a PR", "pull request", "pull requests", "close,draft,merge,ready,reopen,update-branch"],
    ["forgejo", "a PR", "pull request", "pull requests", "close,merge,reopen,update-branch"],
    ["bitbucket", "a PR", "pull request", "pull requests", "close,merge"],
    ["azure-devops", "a PR", "pull request", "pull requests", "close,disable-auto-merge,draft,enable-auto-merge,merge,ready,reopen"],
  ])("retains %s terminology and actions", (kind, article, singular, plural, actions) => {
    const definition = registry.get(kind);
    expect(definition.changeRequest).toMatchObject({ shortLabelWithArticle: article, singular, plural });
    expect([...definition.changeRequestActions].sort()).toEqual(actions.split(","));
  });
  it("claims host-specific routes before generic routes", () => {
    expect(registry.parseChangeRequestUrl("https://git.cafe/a/b/pull/1")?.definition.kind).toBe("gitcafe");
    expect(registry.parseChangeRequestUrl("https://cursor.com/codebase/a/b/pull/1")?.definition.kind).toBe("cursor-origin");
    expect(registry.recognizeRemote("git@gitea.github.example:a/b")?.kind).toBe("forgejo");
  });
});
