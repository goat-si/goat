import { describe, expect, it } from "vitest";
import {
  findPastedThreadLinks,
  scanThreadLinkMatches,
  splitPastedThreadLinks,
} from "./threadLinkPaste.ts";
import { trimEndChars } from "./linearText.ts";
import { seededTextCases } from "./__tests__/seededTextCases.ts";

const ORIGINAL_PROTOCOL = String.raw`(?:goat-thread|t3-thread):\/\/v1\/`;
const ORIGINAL_LABEL = String.raw`[^[\]\n]*`;
const ORIGINAL_ID = String.raw`[^\s()<>[\]]+`;
const ORIGINAL_LINK = new RegExp(
  [
    String.raw`\[(?<wrappedLabel>${ORIGINAL_LABEL})\]\(<${ORIGINAL_PROTOCOL}(?<wrappedId>[^<>\s]+)>\)`,
    String.raw`\[(?<label>${ORIGINAL_LABEL})\]\(${ORIGINAL_PROTOCOL}(?<id>${ORIGINAL_ID})\)`,
    String.raw`\[Thread:\s*(?<chipLabel>${ORIGINAL_LABEL})\]\(thread:(?<chipFirst>[^\s():]+)(?::(?<chipSecond>[^\s()]+))?\)`,
    String.raw`${ORIGINAL_PROTOCOL}(?<bareId>${ORIGINAL_ID})`,
  ].join("|"),
  "g",
);
const ORIGINAL_SENTENCE_PUNCTUATION = /[.,;:!?'"]+$/;

function originalThreadLinkMatches(text: string) {
  return [...text.matchAll(ORIGINAL_LINK)].map((match) => ({
    start: match.index,
    end: match.index + match[0].length,
    groups: Object.fromEntries(
      Object.entries(match.groups ?? {}).filter(([, value]) => value !== undefined),
    ),
  }));
}

describe("linear GOAT thread-link scanner", () => {
  it("matches every original global match and named capture", () => {
    const fixed = [
      "",
      "[](goat-thread://v1/a)",
      "[Title](goat-thread://v1/thr_a)",
      "[Wrapped](<t3-thread://v1/thr_(b)>)",
      "[Thread: Remote](thread:node%3A05:thr_c)",
      "[Thread:\u2003 Local](thread:thr_d)",
      "goat-thread://v1/C:\\work\\a",
      "t3-thread://v1/\\\\server\\share",
      "[문서 🌐](goat-thread://v1/스레드)",
      "[Fix [the] build](goat-thread://v1/thr_e)",
      "[Empty](goat-thread://v1/)",
      "goat-thread://v1/",
      "[Bad\nLabel](goat-thread://v1/no)",
      "[Thread:   ](thread:first:second:third)",
      "[Thread: Empty second](thread:first:)",
      "goat-thread://v1/thr_f...!!!",
    ];
    const random = seededTextCases(
      0xf0123456,
      [
        "goat-thread://v1/",
        "t3-thread://v1/",
        "[Thread:",
        "](thread:",
        "](",
        "](<",
        "[",
        "]",
        "(",
        ")",
        "<",
        ">",
        ":",
        "/",
        "\\",
        " ",
        "\t",
        "\n",
        "a",
        "0",
        ".",
        "é",
        "🌐",
      ],
      400,
    ).map((text) => text.slice(0, 128));
    for (const text of [...fixed, ...random]) {
      expect(scanThreadLinkMatches(text), JSON.stringify(text)).toEqual(
        originalThreadLinkMatches(text),
      );
    }
  });

  it("matches both original trailing-punctuation trims on fixed and seeded IDs", () => {
    const fixed = ["", "...", "thr_a.,;:!?'\"", "C:/work/a!", "문서/🌐..."];
    const random = seededTextCases(0x01234567, ["a", "/", ".", ",", ";", ":", "!", "?", "'", '"', "é", "🌐"]);
    for (const id of [...fixed, ...random]) {
      expect(trimEndChars(id, ".,;:!?'\""), JSON.stringify(id)).toBe(
        id.replace(ORIGINAL_SENTENCE_PUNCTUATION, ""),
      );
    }
  });

  it("bounds scanner work on hostile 65,000-character inputs", () => {
    const cases = [
      "[".repeat(65_000) + "]",
      "[Thread: " + " ".repeat(65_000) + "\u0001",
      "[x](<goat-thread://v1/" + "a".repeat(65_000),
      "goat-thread://v1/" + "a".repeat(65_000),
    ];
    for (const hostile of cases) {
      const meter = { steps: 0 };
      scanThreadLinkMatches(hostile, meter);
      expect(meter.steps).toBeLessThanOrEqual(hostile.length * 12 + 16);
    }
  });

  it("bounds punctuation trimming on a 65,000-character hostile input", () => {
    const meter = { steps: 0 };
    const hostile = "!".repeat(65_000) + "\u0001";
    trimEndChars(hostile, ".,;:!?'\"", meter);
    expect(meter.steps).toBeLessThanOrEqual(hostile.length + 1);
  });
});

describe("findPastedThreadLinks", () => {
  it("reads GOAT thread links, machine-scoped chip links and bare links", () => {
    const text = [
      "[Fix login](goat-thread://v1/thr_a)",
      "[Thread: Wave F](thread:node%3A05:thr_b)",
      "[Thread: Local](thread:thr_c)",
      "see goat-thread://v1/thr_d.",
      "[Wrapped](<goat-thread://v1/thr_(e)>)",
    ].join("\n");
    expect(findPastedThreadLinks(text).map(({ threadId, host, title }) => ({ threadId, host, title }))).toEqual([
      { threadId: "thr_a", host: null, title: "Fix login" },
      { threadId: "thr_b", host: "node:05", title: "Wave F" },
      { threadId: "thr_c", host: null, title: "Local" },
      { threadId: "thr_d", host: null, title: null },
      { threadId: "thr_(e)", host: null, title: "Wrapped" },
    ]);
    expect(findPastedThreadLinks("plain text")).toEqual([]);
  });

  it("keeps sentence punctuation out of a bare link's range", () => {
    const [link] = findPastedThreadLinks("see goat-thread://v1/thr_d.");
    expect("see goat-thread://v1/thr_d.".slice(link?.start, link?.end)).toBe("goat-thread://v1/thr_d");
  });

  it("takes a whole link whose title holds brackets", () => {
    const text = "x [Fix [the] build](goat-thread://v1/thr_1) y";
    const [link] = findPastedThreadLinks(text);
    expect(link).toMatchObject({ threadId: "thr_1", title: "Fix [the] build" });
    expect(text.slice(link?.start, link?.end)).toBe("[Fix [the] build](goat-thread://v1/thr_1)");
  });

  // #5665: "Copy > Thread link" writes a link a person can open outside GOAT: the desktop channel's scheme or the web
  // page's origin. Pasted into a composer (web or mobile) it is still a thread chip.
  it("reads the desktop channel links Copy > Thread link writes, with the machine as the host", () => {
    const text = [
      "[Fix login](goat2-nightly://threads/thr_a)",
      "[Remote](goat2://threads/thr_b?machine=node%3A05)",
      "[Odd](<goat2-dev://threads/thr_(c)>)",
      "see goat2-nightly://threads/thr_d.",
      "mobile goat2://threads/env-1/thr_e",
      "[Encoded](goat2-nightly://threads/a%2Fb)",
    ].join("\n");
    expect(findPastedThreadLinks(text).map(({ threadId, host, title }) => ({ threadId, host, title }))).toEqual([
      { threadId: "thr_a", host: null, title: "Fix login" },
      { threadId: "thr_b", host: "node:05", title: "Remote" },
      { threadId: "thr_(c)", host: null, title: "Odd" },
      { threadId: "thr_d", host: null, title: null },
      { threadId: "thr_e", host: null, title: null },
      { threadId: "a/b", host: null, title: "Encoded" },
    ]);
    const [bare] = findPastedThreadLinks("see goat2-nightly://threads/thr_d.");
    expect("see goat2-nightly://threads/thr_d.".slice(bare?.start, bare?.end)).toBe("goat2-nightly://threads/thr_d");
    expect(findPastedThreadLinks("goat://threads/thr_x goat2-nightly://other/thr_y")).toEqual([]);
  });

  it("reads a same-origin web link only for the origins the composer names", () => {
    const text = "[Web](https://app.trygoat.ai/threads/thr_w?machine=n1) and https://app.trygoat.ai/threads/thr_v";
    expect(findPastedThreadLinks(text)).toEqual([]);
    expect(findPastedThreadLinks(text, { appOrigins: ["https://app.trygoat.ai"] }).map(({ threadId, host, title }) => ({ threadId, host, title }))).toEqual([
      { threadId: "thr_w", host: "n1", title: "Web" },
      { threadId: "thr_v", host: null, title: null },
    ]);
    expect(findPastedThreadLinks("https://evil.example/threads/thr_z", { appOrigins: ["https://app.trygoat.ai"] })).toEqual([]);
    expect(splitPastedThreadLinks("[A](http://127.0.0.1:5733/threads/a)", { appOrigins: ["http://127.0.0.1:5733"] })
      .map((segment) => (segment.kind === "text" ? segment.text : segment.link.threadId))).toEqual(["a", " "]);
  });
});

describe("splitPastedThreadLinks", () => {
  it("stacks a paste of only links in one row", () => {
    const segments = splitPastedThreadLinks("[A](goat-thread://v1/a)\n\n[B](goat-thread://v1/b)\n");
    expect(segments.map((segment) => (segment.kind === "text" ? segment.text : segment.link.threadId))).toEqual([
      "a", " ", "b", " ",
    ]);
  });
  it("keeps prose around links in place", () => {
    const segments = splitPastedThreadLinks("Compare [A](goat-thread://v1/a) with this");
    expect(segments.map((segment) => (segment.kind === "text" ? segment.text : segment.link.threadId))).toEqual([
      "Compare ", "a", " with this",
    ]);
  });
});
