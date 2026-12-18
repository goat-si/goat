import { describe, expect, it } from "vite-plus/test";
import type { ComposerContextId, EnvironmentId, ThreadId } from "@goat2/contracts";
import {
  enrichedLinkPillMaxWidth,
  enrichedLinkVariantPattern,
  enrichedSkillDisplayName,
  enrichedSkillLinkRegex,
  enrichedThreadLinkPresentation,
  ENRICHED_INLINE_FILE_LINK_REGEX,
  threadChipTargets,
} from "./enrichedLinkPresentation";

describe("Enriched link presentation", () => {
  it("caps link pills below the window width, at web's 24rem at most", () => {
    expect(enrichedLinkPillMaxWidth(375)).toBe(225);
    expect(enrichedLinkPillMaxWidth(1366)).toBe(384);
    // Unknown width: native falls back to the text width.
    expect(enrichedLinkPillMaxWidth(0)).toBe(0);
    expect(enrichedLinkPillMaxWidth(Number.NaN)).toBe(0);
  });
  it("finds thread chips with angle-bracketed destinations", () => {
    const here = "env-here" as EnvironmentId;
    expect(threadChipTargets(here, "[A](<goat-thread://v1/thread_a>)")).toEqual([
      { href: "goat-thread://v1/thread_a", environmentId: here, threadId: "thread_a", link: true },
    ]);
  });
  it("recognizes file-shaped code without turning commands or URLs into links", () => {
    for (const path of [
      "src/app.tsx",
      "./README.md",
      "/tmp/report.md",
      "C:\\repo\\app.tsx",
      "app.tsx:12:3",
      "src/http.ts:42-64",
      "http.ts:42-64",
    ]) {
      expect(ENRICHED_INLINE_FILE_LINK_REGEX.test(path), path).toBe(true);
    }
    for (const text of [
      "npm run dev",
      "port:3000",
      "port:3000-3010",
      "TODO:12",
      "example.com",
      "https://example.com/app.tsx",
      "x + y",
      "README.md",
      "/app/settings",
    ]) {
      expect(ENRICHED_INLINE_FILE_LINK_REGEX.test(text), text).toBe(false);
    }
  });

  it("only recognizes complete known skill names and escapes their punctuation", () => {
    const regex = enrichedSkillLinkRegex([{ name: "check" }, { name: "check.mobile" }]);
    expect(regex?.exec("Try $check.mobile next")?.[0]).toBe("$check.mobile");
    expect(regex?.exec("Try $check-mobile next")).toBeNull();
    expect(regex?.exec("Try $checkXmobile next")).toBeNull();
    expect(regex?.exec("prefix$check next")).toBeNull();
    expect(enrichedSkillLinkRegex([])).toBeNull();
  });

  it("matches only the complete URL, including literal regex metacharacters", () => {
    const url = "file:///workspace/app[1].tsx?line=3+4";
    const pattern = new RegExp(enrichedLinkVariantPattern(url));
    expect(pattern.test(url)).toBe(true);
    expect(pattern.test(`${url}/child`)).toBe(false);
    expect(pattern.test("file:///workspace/app1Xtsx?line=34")).toBe(false);
  });

  it("presents thread links as neutral inline thread pills and leaves other links alone", () => {
    expect(enrichedThreadLinkPresentation("t3-thread://v1/thread%3Aproject%3A1")).toEqual({
      icon: { kind: "chip", name: "messages-square" },
      neutralPill: true,
    });
    for (const href of [
      "https://github.com/example/repo/pull/7",
      "https://example.com",
      "t3-context://v1/thread/thread_1",
    ]) {
      expect(enrichedThreadLinkPresentation(href), href).toBeUndefined();
    }
  });

  it("finds each linked thread once and resolves thread records to their own environment", () => {
    const here = "env-here" as EnvironmentId;
    const there = "env-there" as EnvironmentId;
    expect(
      threadChipTargets(
        here,
        "See [A](goat-thread://v1/thread_a), [A again](goat-thread://v1/thread_a) and [B](t3-thread://v1/thread_b).",
        [
          {
            version: 1,
            contextId: "thr1" as ComposerContextId,
            kind: "thread",
            label: "C",
            environmentId: there,
            threadId: "thread_c" as ThreadId,
            title: "C",
          },
        ],
      ),
    ).toEqual([
      { href: "goat-thread://v1/thread_a", environmentId: here, threadId: "thread_a", link: true },
      { href: "t3-thread://v1/thread_b", environmentId: here, threadId: "thread_b", link: true },
      {
        href: "goat-context://v1/thread/thr1",
        environmentId: there,
        threadId: "thread_c",
        link: false,
      },
    ]);
    expect(threadChipTargets(here, "No links here.")).toEqual([]);
  });
});

it("uses a provider skill name unchanged when no display name is set", () => {
  expect(enrichedSkillDisplayName({ name: "plugin:skill-name" })).toBe("plugin:skill-name");
});
