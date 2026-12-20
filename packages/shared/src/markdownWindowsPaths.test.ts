import { expect, it, vi } from "vite-plus/test";
import { unified } from "unified";
import remarkParse from "remark-parse";
import remarkGfm from "remark-gfm";

import {
  remarkKeepWindowsPaths,
  remarkKeepWindowsProsePaths,
  UNFINISHED_DRIVE_PATH,
} from "./markdownWindowsPaths.ts";
import { seededTextCases } from "./linearTextTestUtils.ts";

const ORIGINAL_UNFINISHED_DRIVE_PATH = /(?:^|\W)[A-Za-z]:(?:[\\/]\S*)?$/;

it("matches the original drive-path regex on fixed and seeded inputs", () => {
  const fixed = [
    "",
    "C:",
    "C:/",
    "C:\\Users\\me",
    "before C:/work",
    "before!D:\\work",
    "abcC:/no",
    "_C:/no",
    ".C:/yes",
    "C:",
    "\\",
    "////",
    "\\\\server\\share",
    "문서 🌐C:/작업",
    "C:/work ",
    "C:/work\nD:",
  ];
  const random = seededTextCases(0xdef01234, [
    "A",
    "C",
    "z",
    "0",
    "_",
    ":",
    "/",
    "\\",
    "!",
    ".",
    " ",
    "\n",
    "\u2003",
    "é",
    "🌐",
  ]);
  for (const value of [...fixed, ...random]) {
    expect(UNFINISHED_DRIVE_PATH.exec(value), JSON.stringify(value)).toEqual(
      ORIGINAL_UNFINISHED_DRIVE_PATH.exec(value),
    );
  }
});

it("bounds unfinished-drive scans on 65,000-character hostile inputs", () => {
  for (const hostile of ["a".repeat(65_000) + "C:", "!A:/".repeat(16_250) + "\u0001"]) {
    const meter = { steps: 0 };
    UNFINISHED_DRIVE_PATH.exec(hostile, meter);
    expect(meter.steps).toBeLessThanOrEqual(hostile.length * 2 + 2);
  }
});

const plugins = [
  ["paths and destinations", remarkKeepWindowsPaths],
  ["prose paths", remarkKeepWindowsProsePaths],
] as const;

it.each([
  [String.raw`C:\R&D folder\.t3\shot.png`, String.raw`C:\R&D folder\.t3\shot.png`],
  [String.raw`C:\R&amp;D folder\.t3\shot.png`, String.raw`C:\R&D folder\.t3\shot.png`],
  [String.raw`C:\work\&#x26;foo\.t3\shot.png`, String.raw`C:\work\&foo\.t3\shot.png`],
  [String.raw`C:\work\&bad;\a\.t3\shot.png`, String.raw`C:\work\&bad;\a\.t3\shot.png`],
  ["https://example.com/a&amp;b", "https://example.com/a&b"],
])("preserves Windows separators and decodes entities exactly once: %s", (authored, expected) => {
  const parser = unified().use(remarkParse).use(remarkKeepWindowsPaths);
  for (const prefix of ["", "!"]) {
    expect(parser.parse(`${prefix}[shot](<${authored}>)`)).toMatchObject({
      children: [{ children: [{ url: expected }] }],
    });
  }
  expect(parser.parse(`[shot]: <${authored}>`)).toMatchObject({
    children: [{ type: "definition", url: expected }],
  });
});

// GFM task items remove their "[ ] " marker from a text node the escape scan already saw.
it.each(plugins)("%s keeps drive-path escapes in GFM task list items", (_, plugin) => {
  const processor = unified().use(remarkParse).use(remarkGfm).use(plugin);
  const markdown = [
    "- [ ] long words before the path then C:\\Temp\\out.txt",
    "- [x] D:\\a\\b and a\\_b",
  ].join("\n");
  const texts: string[] = [];
  const visit = (node: { type: string; value?: string; children?: unknown[] }) => {
    if (node.type === "text" && node.value !== undefined) texts.push(node.value);
    for (const child of (node.children ?? []) as (typeof node)[]) visit(child);
  };
  visit(processor.runSync(processor.parse(markdown)) as never);
  expect(texts).toEqual(["long words before the path then C:\\Temp\\out.txt", "D:\\a\\b and a_b"]);
});

it.each(plugins)("%s limits drive-path checks to the word containing each escape", (_, plugin) => {
  const processor = unified().use(remarkParse).use(plugin);
  const identifiers = Array.from({ length: 200 }, (_, index) => `metric_name_${index}`);
  const markdown = `Supported metrics: ${identifiers.map((name) => name.replaceAll("_", "\\_")).join(", ")}.`;
  const test = UNFINISHED_DRIVE_PATH.test;
  let inspectedCharacters = 0;
  using _test = vi.spyOn(UNFINISHED_DRIVE_PATH, "test").mockImplementation((value: string) => {
    inspectedCharacters += value.length;
    return test(value);
  });

  expect(processor.parse(markdown)).toMatchObject({
    children: [
      {
        type: "paragraph",
        children: [{ type: "text", value: `Supported metrics: ${identifiers.join(", ")}.` }],
      },
    ],
  });
  expect(inspectedCharacters).toBeGreaterThan(0);
  expect(inspectedCharacters).toBeLessThan(markdown.length * 2);
});

it.each(plugins)(
  "%s preserves prose paths and ordinary escapes across whitespace boundaries",
  (_, plugin) => {
    const processor = unified().use(remarkParse).use(plugin);
    for (const whitespace of [" ", "\t", "\u00a0", "\u2003", "\u202f", "\ufeff"]) {
      const markdown = String.raw`Before${whitespace}C:\Users\me\_build${whitespace}\*literal\*`;
      expect(processor.parse(markdown)).toMatchObject({
        children: [
          {
            type: "paragraph",
            children: [
              {
                type: "text",
                value: String.raw`Before${whitespace}C:\Users\me\_build${whitespace}*literal*`,
              },
            ],
          },
        ],
      });
    }
  },
);

it.each(plugins)("%s finds each escape's word after earlier escapes in the text", (_, plugin) => {
  const processor = unified().use(remarkParse).use(plugin);
  const markdown = String.raw`one\_two C:\a\_b \*x\* three\_four&#x20;D:\c\_d \*y\* *em*E:\e\_f \*z\*`;
  expect(processor.parse(markdown)).toMatchObject({
    children: [
      {
        type: "paragraph",
        children: [
          { type: "text", value: String.raw`one_two C:\a\_b *x* three_four D:\c\_d *y* ` },
          { type: "emphasis" },
          { type: "text", value: String.raw`E:\e\_f *z*` },
        ],
      },
    ],
  });
});
