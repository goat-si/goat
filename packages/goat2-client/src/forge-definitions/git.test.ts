import { describe, expect, it } from "vitest";
import { canonicalRepositoryPath, normalizeGitRemoteUrl, parseGitRemoteRepository, userlessScpRemoteHost } from "./git.ts";

describe("forge git remote helpers", () => {
  it.each([
    ["https://example.com/Owner/Repo.git", "example.com/owner/repo"],
    ["git@example.com:Owner/Repo.git", "example.com/owner/repo"],
    ["ssh://git@[::1]/Owner/Repo.git", "[::1]/owner/repo"],
    ["C:\\repo", "c:\\repo"],
  ])("normalizes %s", (remote, expected) => {
    expect(normalizeGitRemoteUrl(remote)).toBe(expected);
  });
  it("retains suffixes when asked and identifies userless hosts", () => {
    expect(parseGitRemoteRepository("example.com:owner/repo.git", { keepGitSuffix: true })).toEqual({ host: "example.com", path: "owner/repo.git" });
    expect(userlessScpRemoteHost("example.com:owner/repo")).toBe("example.com");
    expect(userlessScpRemoteHost("C:/repo")).toBeNull();
    expect(canonicalRepositoryPath("OwNer/My%20Repo")).toBe("owner/my%20repo");
  });
});
