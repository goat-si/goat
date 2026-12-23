import { describe, expect, it } from "vitest";

import { cloneUrlRepositoryPath } from "./cloneUrl.ts";

describe("cloneUrlRepositoryPath", () => {
  it("decodes URI path segments safely while retaining literal SCP paths", () => {
    for (const prefix of ["https://host.example/", "ssh://git@host.example/"]) {
      expect(cloneUrlRepositoryPath(`${prefix}Research%20Tools/r%C3%A9sum%C3%A9.git`)).toBe(
        "host.example/Research Tools/résumé",
      );
      for (const path of [
        "team/%2e%2e/repo.git",
        "team/a%2fb.git",
        "team/a%5cb.git",
        "team/bad%FF.git",
        "team/repo%20.git",
      ]) {
        expect(cloneUrlRepositoryPath(`${prefix}${path}`)).toBeNull();
      }
    }
    expect(cloneUrlRepositoryPath("git@host.example:team/repo%20name.git")).toBe(
      "host.example/team/repo%20name",
    );
  });
  it("rejects Windows device names and trailing dots or spaces in every folder", () => {
    for (const segment of [
      "CON",
      "nul.txt",
      "COM1",
      "LPT0",
      "com¹",
      "CONIN$",
      "conout$",
      "aux .txt",
      "repo.",
      "repo ",
    ]) {
      expect(cloneUrlRepositoryPath(`https://github.com/${segment}/repo.git`)).toBeNull();
      expect(cloneUrlRepositoryPath(`https://${segment}/owner/repo.git`)).toBeNull();
      expect(cloneUrlRepositoryPath(`https://github.com/owner/${segment}.git`)).toBeNull();
    }
    expect(cloneUrlRepositoryPath("https://github.com/acme/repo.git")).toBe("github.com/acme/repo");
    expect(cloneUrlRepositoryPath("ssh://git@gitlab.com:2222/group/sub/repo.git")).toBe(
      "gitlab.com/group/sub/repo",
    );
    expect(cloneUrlRepositoryPath("C:/repos/project.git")).toBeNull();
    expect(cloneUrlRepositoryPath("git@forge.example:team#1/spec#2026.git")).toBe(
      "forge.example/team#1/spec#2026",
    );
    expect(cloneUrlRepositoryPath("https://forge.example/team/spec.git#readme")).toBe(
      "forge.example/team/spec",
    );
  });
});
