import { parsePatchFiles } from "@pierre/diffs/utils/parsePatchFiles";
import { describe, expect, it } from "vite-plus/test";

import { excerptRows, fileDiffRows, rowsToPatch } from "@goat2/client/review-guide-tour";

const PATCH = `diff --git a/src/tray.ts b/src/tray.ts
--- a/src/tray.ts
+++ b/src/tray.ts
@@ -10,5 +10,6 @@ function tray()
 const a = 1;
-const size = pick();
+const size = "xs";
+const variant = "tray";
 const b = 2;
 const c = 3;
 const d = 4;
@@ -40,3 +41,2 @@ function footer()
 keep();
-dropped();
 tail();
`;

function parse(patch: string) {
  const file = parsePatchFiles(patch, { cacheKeyPrefix: `test:${patch.length}` })[0]?.files[0];
  if (file === undefined) throw new Error("patch did not parse");
  return file;
}

const rows = fileDiffRows(parse(PATCH));

const LINE_ENDING_CASES = [
  {
    name: "adding the final newline",
    body: "@@ -1 +1 @@\n-same\n\\ No newline at end of file\n+same\n",
  },
  {
    name: "removing the final newline",
    body: "@@ -1 +1 @@\n-same\n+same\n\\ No newline at end of file\n",
  },
  {
    name: "neither side having a final newline",
    body: "@@ -1 +1 @@\n-old\n\\ No newline at end of file\n+new\n\\ No newline at end of file\n",
  },
  {
    name: "CRLF lines",
    body: "@@ -1 +1 @@\n-old\r\n+new\r\n",
  },
  {
    name: "changing CRLF to LF",
    body: "@@ -1 +1 @@\n-same\r\n+same\n",
  },
  {
    name: "context without a final newline",
    body: "@@ -1,2 +1,2 @@\n-old\n+new\n tail\n\\ No newline at end of file\n",
  },
  {
    name: "CRLF context",
    body: "@@ -1,2 +1,2 @@\n-old\r\n+new\r\n tail\r\n",
  },
].map(({ body, ...testCase }) => ({
  ...testCase,
  patch: `diff --git a/src/tray.ts b/src/tray.ts\n--- a/src/tray.ts\n+++ b/src/tray.ts\n${body}`,
  start: 1,
  end: 2,
}));

describe("fileDiffRows", () => {
  it("numbers both sides through context, deletions and additions", () => {
    expect(rows.map((row) => [row.kind, row.oldLine, row.newLine])).toEqual([
      ["context", 10, 10],
      ["deletion", 11, null],
      ["addition", null, 11],
      ["addition", null, 12],
      ["context", 12, 13],
      ["context", 13, 14],
      ["context", 14, 15],
      ["context", 40, 41],
      ["deletion", 41, null],
      ["context", 42, 42],
    ]);
  });
});

describe("excerptRows", () => {
  it("brings the replaced lines along with an excerpt that starts on an addition", () => {
    const shown = excerptRows(rows, { side: "new", start: 11, end: 12 });
    expect(shown.map((row) => row.kind)).toEqual(["deletion", "addition", "addition"]);
  });

  it("selects old-side lines for a removal and stops at the hunk boundary", () => {
    const shown = excerptRows(rows, { side: "old", start: 41, end: 41 });
    expect(shown.map((row) => [row.kind, row.oldLine])).toEqual([["deletion", 41]]);
  });
});

describe("rowsToPatch", () => {
  it.each([{ name: "LF slice", patch: PATCH, start: 10, end: 13 }, ...LINE_ENDING_CASES])(
    "cuts a slice that parses back to the same lines and numbers: $name",
    ({ patch, start, end }) => {
      const original = parse(patch);
      const shown = excerptRows(fileDiffRows(original), { side: "new", start, end });
      const slice = parse(rowsToPatch("src/tray.ts", "src/tray.ts", shown));
      expect(fileDiffRows(slice)).toEqual(shown);
      expect(slice.hunks.map((hunk) => [hunk.noEOFCRDeletions, hunk.noEOFCRAdditions])).toEqual(
        original.hunks
          .filter((_, index) => shown.some((row) => row.hunk === index))
          .map((hunk) => [hunk.noEOFCRDeletions, hunk.noEOFCRAdditions]),
      );
    },
  );

  it.each([
    ["src/line\tbreak.ts", String.raw`src/line\tbreak.ts`],
    ["src/line\nbreak.ts", String.raw`src/line\nbreak.ts`],
  ])("keeps the filename %j through the round trip", (path, escaped) => {
    const original = parse(
      `diff --git "a/${escaped}" "b/${escaped}"\n--- "a/${escaped}"\n+++ "b/${escaped}"\n@@ -1 +1 @@\n-old\n+new\n`,
    );
    expect(original.name).toBe(path);
    const shown = excerptRows(fileDiffRows(original), { side: "new", start: 1, end: 1 });
    expect(parse(rowsToPatch(path, path, shown)).name).toBe(path);
  });

  it("starts a hunk per source hunk so separate hunks stay separate", () => {
    const shown = excerptRows(rows, { side: "old", start: 14, end: 42 });
    const patch = rowsToPatch("src/tray.ts", "src/tray.ts", shown);
    expect(patch.match(/^@@ /gm)).toHaveLength(2);
    expect(patch).toContain("@@ -14,1 +15,1 @@");
    expect(patch).toContain("@@ -40,3 +41,2 @@");
  });
});
