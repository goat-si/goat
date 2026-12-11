import { describe, expect, it } from "vitest";
import { artifactExtension, artifactFilename } from "./artifactDownload.ts";

describe("artifact downloads", () => {
  it("chooses native extensions and safely infers code filenames", () => {
    expect(["html", "markdown", "svg", "mermaid", "chart_json"].map((kind) => artifactExtension(kind, "x"))).toEqual([".html", ".md", ".svg", ".mmd", ".json"]);
    expect(artifactFilename("code", "main.ts")).toBe("main.ts");
    expect(artifactFilename("code", "snippet")).toBe("snippet.txt");
    expect(artifactFilename("markdown", "a/b")).toBe("a-b.md");
  });
});
