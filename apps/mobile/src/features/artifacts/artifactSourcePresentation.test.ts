import { describe, expect, it } from "vite-plus/test";
import { artifactLanguage, artifactLineNumbers } from "./artifactsModel";

describe("artifact source presentation", () => {
  it("recognizes code extensions and falls back to kind", () => {
    expect(artifactLanguage("code", "screen.TSX")).toBe("tsx");
    expect(artifactLanguage("code", "screen.unknown")).toBe("code");
    expect(artifactLanguage("markdown", "screen.ts")).toBe("markdown");
  });

  it("numbers empty and trailing lines", () => {
    expect(artifactLineNumbers("")).toBe("1");
    expect(artifactLineNumbers("first\n\nlast\n")).toBe("1\n2\n3\n4");
  });
});
