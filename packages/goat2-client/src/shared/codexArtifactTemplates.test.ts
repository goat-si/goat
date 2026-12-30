import { describe, expect, it } from "vitest";
import { resolveCodexArtifactTemplate, type CodexArtifactTemplate } from "./codexArtifactTemplates.ts";

describe("resolveCodexArtifactTemplate", () => {
  const skillName = "artifact-template-hello-world";
  it("accepts the template metadata emitted by Codex", () => {
    const skillDirectory = "/Users/test/.codex/skills/" + skillName;
    const expected: CodexArtifactTemplate = { artifactKind: "document", displayName: "Hello World", skillDirectory, skillName };
    expect(resolveCodexArtifactTemplate({
      artifact_kind: "document", display_name: "  Hello World  ", skill_directory: skillDirectory, skill_name: skillName,
    })).toEqual(expected);
  });
  it.each([
    String.raw`C:\Users\test\.codex\skills\artifact-template-hello-world`,
    String.raw`\\server\share\artifact-template-hello-world`,
    "//server/share/artifact-template-hello-world",
  ])("accepts absolute Windows skill directories: %s", (skillDirectory) => {
    const template = resolveCodexArtifactTemplate({
      artifact_kind: "image", display_name: "Reference image", gallery_kind: "product-design",
      skill_directory: skillDirectory, skill_name: "artifact-template-reference-image",
    });
    expect(template).toMatchObject({ artifactKind: "image", galleryKind: "product-design", skillDirectory });
  });
});
