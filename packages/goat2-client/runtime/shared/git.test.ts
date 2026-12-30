import { describe, expect, it } from "vitest";

import { normalizeGitRemoteUrl } from "@goat2/client/forge-definitions";

describe("normalizeGitRemoteUrl", () => {
  it("matches percent-encoded and literal Unicode repository segments", () => {
    expect(
      normalizeGitRemoteUrl("https://code.example/Team/R%C3%A9sum%C3%A9%20%28app%29.git"),
    ).toBe(normalizeGitRemoteUrl("ssh://git@code.example/team/résumé%20(app).git"));
  });
  it("canonicalizes equivalent GitHub remotes across protocol variants", () => {
    expect(normalizeGitRemoteUrl("git@github.com:Sample-Tools/Goat.git")).toBe(
      "github.com/sample-tools/goat",
    );
    expect(normalizeGitRemoteUrl("https://github.com/Sample-Tools/Goat.git")).toBe(
      "github.com/sample-tools/goat",
    );
    expect(normalizeGitRemoteUrl("ssh://git@github.com/Sample-Tools/Goat")).toBe(
      "github.com/sample-tools/goat",
    );
    expect(normalizeGitRemoteUrl("https://github.com/Sample-Tools/goat.git?view=compact")).toBe(
      "github.com/sample-tools/goat",
    );
    expect(normalizeGitRemoteUrl("https://github.com/Sample-Tools/goat.git#section")).toBe(
      "github.com/sample-tools/goat",
    );
    expect(normalizeGitRemoteUrl("ssh://git@code.example.test/owner/repo.git.git")).toBe(
      normalizeGitRemoteUrl("git@code.example.test:owner/repo.git.git"),
    );
  });

  it.each([
    "git@[2001:db8::1]:team/repo.git",
    "[2001:db8::1]:team/repo.git",
    "git@[2001:DB8:0::1]:team/repo.git",
  ])("canonicalizes an IPv6 SCP remote like its SSH URL: %s", (remote) => {
    expect(normalizeGitRemoteUrl(remote)).toBe(
      normalizeGitRemoteUrl("ssh://git@[2001:db8::1]/team/repo.git"),
    );
  });

  it("preserves nested group paths for providers like GitLab", () => {
    expect(normalizeGitRemoteUrl("git@gitlab.com:ExampleOrg/platform/ExampleApp.git")).toBe(
      "gitlab.com/exampleorg/platform/exampleapp",
    );
    expect(normalizeGitRemoteUrl("https://gitlab.com/ExampleOrg/platform/ExampleApp.git")).toBe(
      "gitlab.com/exampleorg/platform/exampleapp",
    );
  });

  it("drops explicit ports from URL-shaped remotes", () => {
    expect(normalizeGitRemoteUrl("https://gitlab.company.com:8443/team/project.git")).toBe(
      "gitlab.company.com/team/project",
    );
    expect(normalizeGitRemoteUrl("ssh://git@gitlab.company.com:2222/team/project.git")).toBe(
      "gitlab.company.com/team/project",
    );
  });

  it("normalizes SCP-like remotes with non-git SSH users", () => {
    expect(normalizeGitRemoteUrl("gitlab@gitlab.example.com:group/project.git")).toBe(
      "gitlab.example.com/group/project",
    );
    expect(normalizeGitRemoteUrl("deploy@bitbucket.org:workspace/repo.git")).toBe(
      "bitbucket.org/workspace/repo",
    );
    expect(normalizeGitRemoteUrl("code.example.test:team/repo.git")).toBe(
      "code.example.test/team/repo",
    );
    expect(normalizeGitRemoteUrl("git@code.example.test:/team/repo.git")).toBe(
      "code.example.test/team/repo",
    );
    expect(normalizeGitRemoteUrl("C:/repos/project")).toBe("c:/repos/project");
    expect(normalizeGitRemoteUrl("git@x:team/project.git")).toBe("x/team/project");
  });

  it("keys a one-segment URL remote by what names the repository", () => {
    expect(normalizeGitRemoteUrl("https://deploy:s3cr3ttok@git.example.com/Repo.git")).toBe(
      "https://git.example.com/repo",
    );
    expect(normalizeGitRemoteUrl("https://0123abcd@git.example.com/repo.git?key=0123abcd#x")).toBe(
      "https://git.example.com/repo",
    );
    expect(normalizeGitRemoteUrl("ftp://deploy:s3cr3ttok@git.example.com/team/repo.git")).toBe(
      "ftp://git.example.com/team/repo",
    );
    expect(normalizeGitRemoteUrl("ssh://git:s3cr3ttok@git.example.com:2222/repo.git")).toBe(
      "ssh://git@git.example.com:2222/repo",
    );
    expect(normalizeGitRemoteUrl("ssh://git@git.example.com/repo.git")).toBe(
      "ssh://git@git.example.com/repo",
    );
    expect(normalizeGitRemoteUrl("https://git.example.com/repo.git")).toBe(
      "https://git.example.com/repo",
    );
    expect(normalizeGitRemoteUrl("/srv/git/Repo.git")).toBe("/srv/git/repo");
  });
});
