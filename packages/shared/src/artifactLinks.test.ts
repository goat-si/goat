import { describe, expect, it } from "vite-plus/test";

import { artifactLinkHref, artifactLinkLabel, formatArtifactLink, parseArtifactLinkHref } from "./artifactLinks.ts";
import vectors from "./artifactLinks.vectors.json" with { type: "json" };

const ID = "art_0123456789abcdef0123456789abcdef";

describe("artifact links", () => {
  it.each(vectors.links)("reads $href", ({ href, version, host }) => {
    expect(parseArtifactLinkHref(href)).toEqual({ artifactId: ID, version, host });
  });

  it.each(vectors.refused)("refuses %s", (href) => {
    expect(parseArtifactLinkHref(href)).toBeNull();
  });

  it("writes what it reads", () => {
    for (const link of [
      { artifactId: ID, version: null, host: null },
      { artifactId: ID, version: 4, host: "peer-b" },
    ]) {
      expect(parseArtifactLinkHref(artifactLinkHref(link))).toEqual(link);
    }
  });

  it.each(vectors.labels)("keeps $title inside its label", ({ title, label }) => {
    expect(artifactLinkLabel(title)).toBe(label);
  });

  it("names an untitled artifact by its id", () => {
    expect(formatArtifactLink({ artifactId: ID }, " ")).toBe(`[${ID}](goat-artifact://v1/${ID})`);
  });
});
