import { describe, expect, it } from "vitest";
import { URL } from "../url.ts";
import { recognizeRemoteWith } from "../__tests__/recognize.ts";
import { definition } from "./definition.ts";

describe("Cursor Origin", () => {
  it("reads, constructs and checks out a change request", () => {
    expect(definition.parseChangeRequestUrl(new URL("https://cursor.com/codebase/Team/Repo/pull/42"))).toMatchObject({ host: "origin.cursor.com", repository: "team/repo", number: 42 });
    expect(definition.changeRequestUrl({ host: "origin.cursor.com", repository: "Team/Repo", number: 42 })).toBe("https://cursor.com/codebase/Team/Repo/pull/42");
    expect(recognizeRemoteWith(definition, "git@origin.cursor.com:Team/Repo.git")?.kind).toBe("cursor-origin");
    expect(definition.checkoutCommand({ number: 42, headBranch: "main" })).toBe("origin pr checkout 42");
  });

  it.each([
    "https://www.cursor.com/codebase/Team/Repo/pull/7/files",
    "http://cursor.com/codebase/team/repo/pull/7",
  ])("reads %s on either cursor.com host", (url) => {
    expect(definition.parseChangeRequestUrl(new URL(url))).toMatchObject({ host: "origin.cursor.com", repository: "team/repo", number: 7 });
  });

  it.each([
    "https://origin.cursor.com/codebase/team/repo/pull/7",
    "https://cursor.example.com/codebase/team/repo/pull/7",
    "https://cursor.com/team/repo/pull/7",
    "https://cursor.com/codebase/team/pull/7",
    "https://cursor.com/codebase/team/repo/pull/0",
    "https://cursor.com/codebase/team/repo/pull/7x",
    "ftp://cursor.com/codebase/team/repo/pull/7",
  ])("does not read %s", (url) => {
    expect(definition.parseChangeRequestUrl(new URL(url))).toBeNull();
  });

  it("recognizes only Origin's git host and checks change request references", () => {
    expect(recognizeRemoteWith(definition, "https://origin.cursor.com/team/repo.git")).toEqual({ kind: "cursor-origin", name: "Cursor Origin", baseUrl: "https://cursor.com/codebase" });
    expect(recognizeRemoteWith(definition, "git@cursor.com:team/repo.git")).toBeNull();
    expect(recognizeRemoteWith(definition, "https://github.com/team/repo.git")).toBeNull();
    expect(definition.isChangeRequestReference("https://cursor.com/codebase/team/repo/pull/3")).toBe(true);
    expect(definition.isChangeRequestReference("not a url")).toBe(false);
    expect(definition.checkoutCommandArgument("origin pr checkout  12 ")).toBe("12");
    expect(definition.checkoutCommandArgument("gh pr checkout 12")).toBeNull();
    expect(definition.changeRequestCloseCommand?.test("origin pr merge 3")).toBe(true);
  });
});
