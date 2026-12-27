import { describe, expect, it } from "vitest";
import { artifactCodeLanguage, artifactLineCount, comparesVisually } from "./artifactPresentation.ts";

describe("artifactCodeLanguage", () => {
  it("names a code artifact's language from its title's extension", () => {
    expect(artifactCodeLanguage("code", "rateLimiter.ts")).toBe("ts");
    expect(artifactCodeLanguage("code", "App.TSX")).toBe("tsx");
    expect(artifactCodeLanguage("code", "build.rs")).toBe("rust");
    expect(artifactCodeLanguage("code", "main.py")).toBe("python");
    expect(artifactCodeLanguage("code", "deploy.sh")).toBe("bash");
    expect(artifactCodeLanguage("code", "notes")).toBe("text");
    expect(artifactCodeLanguage("code", "archive.tar.unknown")).toBe("text");
  });
  it("uses the kind's own language for the other kinds", () => {
    expect(artifactCodeLanguage("html", "report")).toBe("html");
    expect(artifactCodeLanguage("svg", "diagram.svg")).toBe("xml");
    expect(artifactCodeLanguage("chart_json", "x")).toBe("json");
    expect(artifactCodeLanguage("markdown", "x")).toBe("markdown");
    expect(artifactCodeLanguage("mermaid", "x")).toBe("mermaid");
  });
});

describe("artifactLineCount", () => {
  it("counts lines without the final newline", () => {
    expect(artifactLineCount("")).toBe(0);
    expect(artifactLineCount("a")).toBe(1);
    expect(artifactLineCount("a\nb\n")).toBe(2);
    expect(artifactLineCount("a\r\nb")).toBe(2);
  });
});

describe("comparesVisually", () => {
  it("offers a side-by-side preview for kinds that have one", () => {
    for (const kind of ["markdown", "svg", "mermaid", "chart_json"]) expect(comparesVisually(kind)).toBe(true);
    expect(comparesVisually("code")).toBe(false);
    // One live render per artifact and connection: two HTML frames would cut the first one's storage bridge.
    expect(comparesVisually("html")).toBe(false);
  });
});

