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
