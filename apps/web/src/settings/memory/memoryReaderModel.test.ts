import { describe, expect, it } from "vitest";
import {
  dropLeadingTitleHeading,
  parseMemoryFactMeta,
  prepareMemoryReadView,
  stripInlineComments,
} from "./memoryReaderModel.ts";
import { buildMemoryPageSlug } from "./memoryPageSlug.ts";

const HOST_PAGE = "---\nid: 01JE9MCPV20000000000000001\nkind: people\ntitle: 병준\n---\n\n# 병준\n\n## Current\n<!-- fact:people.jun observed:2026-12-01 src:user -->\n- 병준은 서울 타임존에서 작업한다.\n<!-- fact:people.editor observed:2026-11-30 src:thread -->\n- Prefers __bold__ notes and ![diagram](https://example.com/d.png) links.\n\n## History\n<!-- fact:people.jun observed:2026-11-15 superseded:2026-12-01 src:user -->\n- [2026-11-15] Previously worked from Busan.\n";

describe("prepareMemoryReadView", () => {
  it("drops the frontmatter block and reads its title", () => {
    const view = prepareMemoryReadView(HOST_PAGE);
    expect(view.title).toBe("병준");
    expect(view.body.startsWith("# 병준\n")).toBe(true);
    expect(view.body).not.toContain("01JE9MCPV20000000000000001");
    expect(view.frontmatter?.fields.get("kind")).toBe("people");
  });

  it("leaves a file without frontmatter as is and does not treat a later rule as frontmatter", () => {
    const content = "# Notes\n\n---\n\n- one\n";
    expect(prepareMemoryReadView(content)).toEqual({ body: content, frontmatter: null, title: null });
    expect(prepareMemoryReadView("---\nno closing fence\n").frontmatter).toBeNull();
  });

  it("drops a leading heading only when it repeats the title", () => {
    expect(dropLeadingTitleHeading("# 병준\n\n## Current\n", "병준")).toBe("## Current\n");
    expect(dropLeadingTitleHeading("# Other\n", "병준")).toBe("# Other\n");
    expect(dropLeadingTitleHeading("# 병준\n", null)).toBe("# 병준\n");
  });
});

describe("parseMemoryFactMeta", () => {
  it("reads observed, source and superseded from fact, mem and episodic comments", () => {
    expect(parseMemoryFactMeta("<!-- fact:people.jun observed:2026-11-15 superseded:2026-12-01 src:user -->")).toEqual({
      observed: "2026-11-15",
      source: "user",
      superseded: "2026-12-01",
    });
    expect(parseMemoryFactMeta("<!-- mem:01JE9 src:dream provenance:thread:t1 -->")).toEqual({
      observed: null,
      source: "dream",
      superseded: null,
    });
    expect(
      parseMemoryFactMeta("<!-- e:01JE9A00000000000000000001 src:web:evil.example observed:2026-12-02 scope:shared -->"),
    ).toEqual({ observed: "2026-12-02", source: "web:evil.example", superseded: null });
  });

  it("returns null for plain comments", () => {
    expect(parseMemoryFactMeta("<!-- TODO: tidy -->")).toBeNull();
    expect(parseMemoryFactMeta("not a comment")).toBeNull();
  });

  it("strips inline comments from a fact line", () => {
    expect(stripInlineComments("<!-- observed:2026-12-01 --> Pen 2 memory sync <!-- x -->mounts")).toBe(
      "Pen 2 memory sync mounts",
    );
  });
});

describe("buildMemoryPageSlug", () => {
  it("keeps Unicode letters and digits the host accepts", () => {
    expect(buildMemoryPageSlug("서울 출장 메모")).toBe("서울-출장-메모");
    expect(buildMemoryPageSlug("東京 プロジェクト")).toBe("東京-プロジェクト");
    expect(buildMemoryPageSlug("Café Ünïcode")).toBe("Café-Ünïcode");
    // Decomposed input is NFC-normalized first, as the host does.
    expect(buildMemoryPageSlug("Cafe\u0301")).toBe("Caf\u00e9");
    expect(buildMemoryPageSlug("release v2.5.md")).toBe("release-v2.5");
  });

  it("applies the host's dot, length and reserved-name rules", () => {
    expect(buildMemoryPageSlug(".hidden.")).toBe("hidden");
    expect(buildMemoryPageSlug("con")).toBe("page-con");
    expect(buildMemoryPageSlug("COM1.notes")).toBe("page-COM1.notes");
    expect(buildMemoryPageSlug("!!!")).toBeNull();
    const long = buildMemoryPageSlug("가".repeat(100));
    expect(new TextEncoder().encode(long ?? "").byteLength).toBeLessThanOrEqual(120);
    expect(long?.length).toBe(40);
  });
});
