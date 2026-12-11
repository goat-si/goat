import { describe, expect, it } from "vitest";
import { resolveIssuePreviewTarget } from "./IssueLinkPreview";
const project = { id: "p", environmentId: "env", repositoryIdentity: { provider: "github", canonicalKey: "github.com/owner/repo" } };
describe("issue preview target", () => {
  it("uses only a configured GitHub host and preserves the repository and issue number", () => {
    expect(resolveIssuePreviewTarget("https://github.com/owner/repo/issues/7#issuecomment-1", [project], "env")).toEqual({ projectId: "p", host: "github.com", repository: "owner/repo", number: 7 });
    expect(resolveIssuePreviewTarget("https://github.com/other/repo/issues/8", [project], "env")).toEqual({ projectId: "p", host: "github.com", repository: "other/repo", number: 8 });
    const enterprise = { ...project, repositoryIdentity: { provider: "github", canonicalKey: "git.example:8443/team/repo" } };
    expect(resolveIssuePreviewTarget("https://git.example:8443/team/repo/issues/2", [enterprise], "env")?.host).toBe("git.example:8443");
  });
  it("does not resolve unconfigured authorities, other providers or unsafe links", () => {
    for (const url of ["http://github.com/owner/repo/issues/7", "https://github.com@evil.example/owner/repo/issues/7", "https://evil.example/owner/repo/issues/7", "https://github.com/owner/repo/pull/7", "https://github.com/owner/repo/issues/0", "https://github.com/owner/repo/issues/4294967296"]) expect(resolveIssuePreviewTarget(url, [project], "env")).toBeNull();
    expect(resolveIssuePreviewTarget("https://github.com/owner/repo/issues/7", [{ ...project, repositoryIdentity: { ...project.repositoryIdentity, provider: "gitlab" } }], "env")).toBeNull();
    expect(resolveIssuePreviewTarget("https://github.com/owner/repo/issues/7", [project], "other")).toBeNull();
  });
});
