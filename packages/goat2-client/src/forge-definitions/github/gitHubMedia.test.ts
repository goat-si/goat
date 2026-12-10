import { describe, expect, it } from "vitest";
import { gitHubLfsMediaUrl } from "./gitHubMedia.ts";

describe("GitHub LFS media URL", () => {
  it("rewrites an eligible raw URL and rejects invalid or credentialed URLs", () => {
    expect(gitHubLfsMediaUrl("https://raw.githubusercontent.com/a/b/main/file.png?x=1")).toBe("https://media.githubusercontent.com/media/a/b/main/file.png?x=1");
    expect(gitHubLfsMediaUrl("not a URL")).toBeNull();
    expect(gitHubLfsMediaUrl("https://user:pass@raw.githubusercontent.com/a/b/main/file.png")).toBeNull();
  });
});
