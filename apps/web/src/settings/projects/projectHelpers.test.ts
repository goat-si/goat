import { expect, it } from "vitest";
import { parseCloneRepositoryInput } from "./projectHelpers.ts";

it.each(["git", "https", "http"])("keeps credentials out of the %s clone command and request", (scheme) => {
  const result = parseCloneRepositoryInput({
    repository: scheme + "://user:pass@example.org:9418/team/repo.git?private=1#frag",
    protocol: "https", destination: "/work/repo", title: "",
  });
  expect(result.ok).toBe(true);
  if (!result.ok) return;
  expect(result.target.cloneUrl).toBe(scheme + "://example.org:9418/team/repo.git");
  expect(result.target.gitCloneCommand).toBe("git clone -- " + result.target.cloneUrl + " /work/repo");
});

it("preserves SSH accounts and rejects malformed Git paths", () => {
  const parse = (repository: string) => parseCloneRepositoryInput({repository, protocol: "ssh", destination: "/work/repo", title: ""});
  expect(parse("ssh://git:pass@example.org/team/repo.git?private=1")).toMatchObject({
    ok: true, target: { cloneUrl: "ssh://git@example.org/team/repo.git" },
  });
  expect(parse("git://example.org/%2e%2e/other")).toEqual({ok: false, reason: "invalid_repo"});
});
