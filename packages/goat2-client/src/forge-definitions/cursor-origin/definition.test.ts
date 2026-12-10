import { describe, expect, it } from "vitest";
import { URL } from "../url.ts";
import { recognizeRemoteWith } from "../definition.ts";
import { definition } from "./definition.ts";

describe("Cursor Origin", () => {
  it("reads, constructs and checks out a change request", () => {
    expect(definition.parseChangeRequestUrl(new URL("https://cursor.com/codebase/Team/Repo/pull/42"))).toMatchObject({ host: "origin.cursor.com", repository: "team/repo", number: 42 });
    expect(definition.changeRequestUrl({ host: "origin.cursor.com", repository: "Team/Repo", number: 42 })).toBe("https://cursor.com/codebase/Team/Repo/pull/42");
    expect(recognizeRemoteWith(definition, "git@origin.cursor.com:Team/Repo.git")?.kind).toBe("cursor-origin");
    expect(definition.checkoutCommand({ number: 42, headBranch: "main" })).toBe("origin pr checkout 42");
  });
});
