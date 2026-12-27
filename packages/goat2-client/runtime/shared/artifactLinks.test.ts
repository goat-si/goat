import { describe, expect, it } from "vitest";

import { artifactLinkHref, artifactLinkLabel, formatArtifactLink, parseArtifactLinkHref } from "./artifactLinks.ts";

// The host, the phones and this parser read the same vectors, at the path the native tests name.
const fs = (await import("node:fs" as string)) as { readFileSync(path: object, encoding: "utf8"): string };
const vectors = JSON.parse(fs.readFileSync(new URL("../../../shared/src/artifactLinks.vectors.json", (import.meta as unknown as { readonly url: string }).url), "utf8")) as {
  readonly links: ReadonlyArray<{ readonly href: string; readonly version: number | null; readonly host: string | null }>;
  readonly refused: ReadonlyArray<string>;
  readonly labels: ReadonlyArray<{ readonly title: string; readonly label: string }>;
};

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
