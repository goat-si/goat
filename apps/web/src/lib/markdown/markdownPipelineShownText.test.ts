// The markdown pipeline by what a reader sees: typed whitespace, pictures and absolute paths.
import { expect, it } from "vitest";
import { type PluggableList, unified } from "unified";
import rehypeRaw from "rehype-raw";
import remarkGfm from "remark-gfm";
import remarkParse from "remark-parse";
import remarkMath from "remark-math";
import remarkRehype from "remark-rehype";
import type { Link, Root, RootContent } from "mdast";
import {
  CHAT_MARKDOWN_REHYPE_PLUGINS,
  CHAT_MARKDOWN_REMARK_PLUGINS,
  CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS,
  CHAT_USER_MARKDOWN_REMARK_PLUGINS,
  remarkAssistantInsights,
  remarkEnableOrderedListNumbers,
} from "./markdownPipeline.ts";

type ShownNode = {
  type: string;
  tagName?: string;
  value?: string;
  properties?: Record<string, unknown>;
  children?: ShownNode[];
};
const SHOWN_BLOCKS = new Set([
  "p",
  "li",
  "blockquote",
  "ul",
  "ol",
  "pre",
  "h1",
  "h2",
  "table",
  "tr",
]);

/** The text a browser shows, by line: whitespace collapses except in `pre` and kept whitespace. */
function shownText(tree: ShownNode): string {
  let out = "";
  const visit = (node: ShownNode, keep: boolean) => {
    if (node.type === "text") {
      const value = node.value ?? "";
      out += keep
        ? value.replace(/ /g, "\u0001").replace(/\t/g, "\u0002")
        : value.replace(/[ \t\r\n]/g, " ");
    }
    if (node.properties?.alt !== undefined) out += String(node.properties.alt);
    if (node.tagName === "br" || SHOWN_BLOCKS.has(node.tagName ?? "")) out += "\n";
    const inner =
      keep || node.tagName === "pre" || node.properties?.dataLeadingWhitespace !== undefined;
    node.children?.forEach((child) => visit(child, inner));
    if (SHOWN_BLOCKS.has(node.tagName ?? "")) out += "\n";
  };
  visit(tree, false);
  return out
    .split("\n")
    .map((line) => line.replace(/ +/g, " ").replace(/^ | $/g, ""))
    .filter(Boolean)
    .join("\n")
    .replace(/\u0001/g, " ")
    .replace(/\u0002/g, "\t");
}

const hastRenderer = (plugins: PluggableList) => {
  const processor = unified()
    .use(remarkParse)
    .use(plugins)
    .use(remarkRehype, { allowDangerousHtml: true });
  return (markdown: string) => processor.runSync(processor.parse(markdown), markdown) as ShownNode;
};
const userMessage = hastRenderer([
  ...CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS,
  ...CHAT_USER_MARKDOWN_REMARK_PLUGINS,
]);
const commonMarkUserMessage = hastRenderer([
  ...CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS,
  [remarkGfm, { singleTilde: false }],
]);
/** The tree with the restored indentation taken out, with the empty texts and positions it leaves. */
const withoutRestoredWhitespace = ({
  position: _position,
  ...node
}: ShownNode & { position?: unknown }): ShownNode => ({
  ...node,
  ...(node.children && {
    children: node.children
      .filter(
        (child) =>
          child.properties?.dataLeadingWhitespace === undefined &&
          !(child.type === "text" && child.value === ""),
      )
      .map(withoutRestoredWhitespace),
  }),
});
const linkTargets = (node: ShownNode): [string, unknown][] =>
  node.properties?.href === undefined
    ? (node.children ?? []).flatMap(linkTargets)
    : [[shownText(node), node.properties.href]];

it("shows the spaces and tabs typed at the start of each line of a user message", () => {
  const shown = (markdown: string) => shownText(userMessage(markdown));
  const outline = "Plan\n   Step one\n   Step two\n        Detail a\n        Detail b";
  expect(shown(outline)).toBe(outline);
  expect(shown(outline.replaceAll("\n", "\r\n"))).toBe(outline);
  expect(shown("   First line\nnext\n\n  New paragraph")).toBe(
    "   First line\nnext\n  New paragraph",
  );
  expect(shown("Plan\n\tTabbed\n \t Mixed")).toBe("Plan\n\tTabbed\n \t Mixed");
  expect(shown("Plan  \n   After a hard break\\\n   and an escaped one")).toBe(
    "Plan\n   After a hard break\n   and an escaped one",
  );
  expect(shown("- item\n  continued")).toBe("item\ncontinued");
  expect(shown("- item\n    more")).toBe("item\n  more");
  expect(shown("- item\ncontinued")).toBe("item\ncontinued");
  expect(shown("- item\n continued")).toBe("item\ncontinued");
  expect(shown("1. one\n      two")).toBe("one\n   two");
  expect(shown("- item\n\tsplit tab")).toBe("item\n  split tab");
  expect(shown("- item\n\n     second paragraph")).toBe("item\n   second paragraph");
  expect(shown("- [ ] task\n      under the task")).toBe("task\n    under the task");
  for (const task of ["task", "**task**", "[task](https://example.com)", "`task`"]) {
    expect(shown(`- [ ] ${task}\n    detail`), task).toBe("task\n  detail");
  }
  expect(shown("-   x\n     y")).toBe("x\n y");
  expect(shown("-    x\n         y")).toBe("x\n    y");
  expect(shown("-\tx\n\t  y")).toBe("x\n  y");
  expect(shown("10.  x\n       y")).toBe("x\n  y");
  expect(shown("> a\n>    b")).toBe("a\n   b");
  expect(shown(">    first")).toBe("   first");
  expect(shown("> a\n   lazy")).toBe("a\nlazy");
  expect(shown("> - item\n>     more")).toBe("item\n  more");
  expect(shown("- > a\n  >    b")).toBe("a\n   b");
  expect(shown("- a\n  - b\n      c")).toBe("a\nb\n  c");
  // List recovery reparses over-indented content; its first line sets the indentation.
  expect(shown("-       first block\n        continued\n          deeper")).toBe(
    "first block\ncontinued\n  deeper",
  );

  // A space or tab written as a character reference after the indentation is dropped, as it is
  // without the indentation; only the typed indentation is added.
  for (const reference of ["&#32;", "&#x20;", "&#9;", "&Tab;"]) {
    expect(shown(`a\n ${reference}b`), reference).toBe("a\n b");
    expect(shown(`a  \n\t${reference}b`), reference).toBe("a\n\tb");
    expect(shown(`a\\\r\n  ${reference}${reference}b`), reference).toBe("a\n  b");
  }
  // Converting to HTML also drops the spaces that start code or a link's text after a line break.
  expect(shown("a\n   ` npm i`")).toBe("a\n   npm i");
  expect(shown("a\n  [ docs](https://example.com)")).toBe("a\n  docs");
  expect(shown("  &#32;b")).toBe("b");
  expect(shown("a\n   ***&#32;b***")).toBe("a\nb");

  const inline = "Plan\n   **bold** [link](https://example.com) `code` ~/a and ~~gone~~ /tmp/a.ts";
  const alert = ">  [!NOTE]\n>    indented body";
  expect(shown(inline)).toBe("Plan\n   bold link code ~/a and gone /tmp/a.ts");
  expect(shown(alert)).toBe("   indented body");
  for (const markdown of [inline, alert]) {
    expect(withoutRestoredWhitespace(userMessage(markdown)), markdown).toEqual(
      withoutRestoredWhitespace(commonMarkUserMessage(markdown)),
    );
  }
  expect(linkTargets(userMessage(inline))).toEqual(linkTargets(commonMarkUserMessage(inline)));
  expect(linkTargets(userMessage(inline)).map(([label]) => label)).toEqual(["link", "/tmp/a.ts"]);

  // A line ending written as a character reference is not a source line: it never takes a typed
  // line's indentation, and no typed line's indentation moves onto it.
  const decoded = shown("a &#10; b\n  c").split("\n");
  expect(decoded.slice(0, 2)).toEqual(["a", "b"]);
  expect(["c", "  c"]).toContain(decoded[2]);

  for (const markdown of [
    "```\n   code\n  more\n```",
    "Plan\n\n    code\n      deeper",
    "- item\n\n      code",
  ]) {
    expect(userMessage(markdown), markdown).toEqual(commonMarkUserMessage(markdown));
  }
  for (const plugins of [CHAT_MARKDOWN_REMARK_PLUGINS, CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS]) {
    expect(shownText(hastRenderer(plugins)(outline)).replaceAll("\n", " ")).toBe(
      "Plan Step one Step two Detail a Detail b",
    );
  }
});

it("adds only the typed indentation, and renders what follows it as without it", () => {
  const starts = [
    "b",
    "*b*",
    "`b`",
    "~~b~~",
    "[b](https://example.com)",
    "![b](https://example.com/b.png)",
    "https://example.com/b",
    "/tmp/b.ts",
    "~/b",
    "@b",
    "$b",
    "&amp;b",
    "&nbsp;b",
    "&#32;b",
    "&#x20;b",
    "&#9;b",
    "&Tab;b",
    "&#32;&#9;b",
    "&#32;* b",
    "&#32;`b`",
    "&#32;**b**",
    "` b`",
    "[ b](https://example.com)",
    "**&#32;b**",
    "***&#32;b***",
    "[ b]",
  ];
  const lines = [
    (indent: string, start: string, join: string) => `a${join}${indent}${start}`,
    (indent: string, start: string, join: string) => `> a${join}> ${indent}${start}`,
    (indent: string, start: string, join: string) => `- a${join}  ${indent}${start}`,
  ];
  for (const indent of ["", " ", "   ", "\t", " \t"]) {
    for (const start of starts) {
      // Without the indentation, an image alone on a CRLF line breaks twice: the image-line break
      // leaves the CR behind, which breaks again.
      const joins = start.startsWith("!") ? ["\n", "  \n", "\\\n"] : ["\n", "\r\n", "  \n", "\\\n"];
      const markdowns = [
        ...joins.flatMap((join) => lines.map((line) => line(indent, start, join))),
        // A paragraph's first line takes at most three spaces before it reads as code.
        ...(indent.includes("\t") ? [] : [`${indent}${start}`, `> ${indent}${start}`]),
      ];
      for (const markdown of markdowns) {
        const label = JSON.stringify(markdown);
        expect(withoutRestoredWhitespace(userMessage(markdown)), label).toEqual(
          withoutRestoredWhitespace(commonMarkUserMessage(markdown)),
        );
        const shown = shownText(userMessage(markdown)).split("\n");
        const before = shownText(commonMarkUserMessage(markdown)).split("\n");
        expect(shown.length, label).toBe(before.length);
        shown.forEach((line, index) =>
          expect([before[index], `${indent}${before[index]}`], label).toContain(line),
        );
      }
    }
  }
});

it("moves a <picture>'s color-scheme sources onto its <img>, which the renderer resolves", () => {
  const processor = unified()
    .use(remarkParse)
    .use(CHAT_MARKDOWN_REMARK_PLUGINS)
    .use(remarkRehype, { allowDangerousHtml: true })
    .use(CHAT_MARKDOWN_REHYPE_PLUGINS);
  type Node = { type: string; tagName?: string; properties?: object; children?: Node[] };
  const tags = (node: Node): string[] => [
    ...(node.tagName ? [node.tagName] : []),
    ...(node.children ?? []).flatMap(tags),
  ];
  const images = (node: Node): Node[] =>
    node.tagName === "img" ? [node] : (node.children ?? []).flatMap(images);
  const tree = processor.runSync(
    processor.parse(
      [
        "<picture>",
        '  <source media="(prefers-color-scheme: dark)" srcset="docs/dark.webp 1x, docs/dark@2x.webp 2x">',
        '  <source media="(prefers-color-scheme: dark)" srcset="docs/dark-unused.webp">',
        '  <source media="(min-width: 600px)" srcset="docs/wide.webp">',
        '  <img src="docs/light.webp" alt="Studio">',
        "</picture>",
        "",
        '<picture><source media="(prefers-color-scheme: light)" srcset="javascript:alert(1)"><img src="docs/dark.webp"></picture>',
        "",
        String.raw`<picture><source media="(prefers-color-scheme: dark)" srcset="C:\shots\dark.png"><img src="C:\shots\light.png"></picture>`,
      ].join("\n"),
    ),
  ) as Node;

  expect(tags(tree)).toEqual(["picture", "img", "p", "picture", "img", "p", "picture", "img"]);
  expect(images(tree).map((image) => image.properties)).toEqual([
    { src: "docs/light.webp", alt: "Studio", dataDarkSrc: "docs/dark.webp" },
    { src: "docs/dark.webp" },
    { dataLocalSrc: String.raw`C:\shots\light.png`, dataDarkSrc: "file:///C:/shots/dark.png" },
  ]);
});

it("links complete absolute paths in prose and skips shortened ones", () => {
  const path =
    "/tmp/claude-1000/-home-user--goat-worktrees-app-goat-abc123/session/scratchpad/notes.md";
  const processor = unified().use(remarkParse).use(CHAT_MARKDOWN_REMARK_PLUGINS);
  const links = (markdown: string) => {
    const urls: string[] = [];
    const visit = (node: Root | RootContent) => {
      if (node.type === "link") urls.push(node.url);
      if ("children" in node) node.children.forEach(visit);
    };
    visit(processor.runSync(processor.parse(markdown), markdown) as Root);
    return urls;
  };
  expect(links(`Saved to ${path} and /tmp/other.txt.`)).toEqual([path, "/tmp/other.txt"]);
  expect(links(`See (${path}:12).`)).toEqual([`${path}:12`]);
  expect(links("See /tmp/report(1).txt. and /tmp/app/[id]/page.tsx.")).toEqual([
    "/tmp/report(1).txt",
    "/tmp/app/[id]/page.tsx",
  ]);
  expect(links("(see /tmp/claude-1000/...). and /tmp/claude-1000/….")).toEqual([]);
  expect(links("Served at /index.html; GET /api/users.json; see /tmp/x.md:3.")).toEqual([
    "/tmp/x.md:3",
  ]);
  expect(
    links(
      '<a title="</a>" href="https://example.com">/tmp/notes.md</a> and **<a href="x">/tmp/a.md</a>**',
    ),
  ).toEqual([]);
  expect(
    links("Config lives in /Users/me/Library/Application Support/GOAT/settings.json now."),
  ).toEqual([]);
  expect(links(`/chat/settings and https://example.com${path}`)).toEqual([
    `https://example.com${path}`,
  ]);
  expect(links(`[notes](${path}) and \`${path}\``)).toEqual([path]);
  expect(links(`\`\`\`\n${path}\n\`\`\``)).toEqual([]);
});

it.each([
  ["default", CHAT_MARKDOWN_REMARK_PLUGINS],
  ["with breaks", CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS],
] as const)("keeps backslashes in Windows image destinations (%s)", (_, plugins) => {
  const processor = unified()
    .use(remarkParse)
    .use(plugins)
    .use(remarkRehype, { allowDangerousHtml: true })
    .use(CHAT_MARKDOWN_REHYPE_PLUGINS);
  type Node = { tagName?: string; properties?: Record<string, unknown>; children?: Node[] };
  const localSources = (markdown: string): unknown[] => {
    const sources: unknown[] = [];
    const visit = (node: Node) => {
      if (node.tagName === "img") sources.push(node.properties?.dataLocalSrc);
      node.children?.forEach(visit);
    };
    visit(processor.runSync(processor.parse(markdown)) as Node);
    return sources;
  };
  // "\_", "\*", and "\." read as CommonMark escapes elsewhere, but in a drive path each backslash is a
  // separator. The renderer rejects an encoded "%5C", so the path must reach it as written.
  for (const path of [
    String.raw`D:\workspace\_tmp\preview.png`,
    String.raw`D:\workspace\_artifacts\my_shot_1.png`,
    String.raw`D:\work\*out*\.t3\shot.png`,
  ]) {
    expect(localSources(`![preview](${path})`)).toEqual([path]);
  }
  expect(localSources(String.raw`![preview](<D:\work space\_tmp\a.png>)`)).toEqual([
    String.raw`D:\work%20space\_tmp\a.png`,
  ]);
  expect(localSources("![preview](D:/workspace/_tmp/preview.png)")).toEqual([
    "D:/workspace/_tmp/preview.png",
  ]);
});

it.each([
  ["default", CHAT_MARKDOWN_REMARK_PLUGINS],
  ["with breaks", CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS],
] as const)(
  "normalizes local image separators before punctuation escapes (%s)",
  (_, plugins) => {
    const processor = unified().use(remarkParse).use(plugins);
    const check = (source: string, url: string) => {
      expect(processor.parse(`![shot](${source})`)).toMatchObject({
        children: [{ children: [{ type: "image", url }] }],
      });
    };
    check(String.raw`images\_assets\shot.png`, "images/_assets/shot.png");
    check(String.raw`.\_assets\shot.png`, "./_assets/shot.png");
    check(String.raw`file:///C:\work\_images\shot.png`, "file:///C:/work/_images/shot.png");
    check(String.raw`file://D:\work\_images\shot.png`, "file://D:/work/_images/shot.png");
    check(String.raw`images\..\shot.png`, "");
    check(String.raw`file:///C:\work\%2e%2e\shot.png`, "");
    check(String.raw`images\_assets/shot.png`, "images/_assets/shot.png");
    check(String.raw`https://example.test/a\_b.png`, "https://example.test/a_b.png");
    check(String.raw`logo\_dark.png`, "logo_dark.png");
    check(String.raw`images/logo\_dark.png`, "images/logo_dark.png");
    check(String.raw`file://localhost/C:\work\_assets\shot.png`, "file://localhost/C:/work/_assets/shot.png");
    check(String.raw`images\_assets\one%5Ctwo.png`, "images/_assets/one%5Ctwo.png");
    check(String.raw`images\_assets\shot.png#top`, "images/_assets/shot.png#top");
  },
);
