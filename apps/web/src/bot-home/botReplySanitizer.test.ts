import { describe, expect, it } from "vitest";
import { projectGoat2Thread } from "../timeline/testing/projectGoat2Thread.ts";
import {
  couldBeSuppressedBotAssistantReplyPrefix,
  isSuppressedBotAssistantReply,
  sanitizeBotAssistantText,
} from "./botReplySanitizer.ts";

const SCREENSHOT_LEAK = [
  "NO_REPLY",
  "user",
  "<USER_REQUEST>",
  '[GOAT watchdog: SILENT_DEATH] Your worker for "[bot-ui-mobilecleanchat] mobile bot chat: stop rendering cross-thread/watchdog notices as user bubbles [$cxc-loop $dev-design]" (thr_8a38661962a6b9fe1dbd9a6a321e23f9) stopped at 2026-12-18T10:36:11Z without reporting a result. Treat that work as failed: read its log, then retry it or tell the person.',
  "Silent worker recap (thr_8a38661962a6b9fe1dbd9a6a321e23f9, completed silently): 5 command(s) (0 failed), 0 file edit(s), 4 other tool call(s).",
  "Recent steps: ran command (exit 0); ran command (exit 0); ran command (exit 0); ran command (exit 0); ran command (exit 0).",
  "</USER_REQUEST>",
  "<ADDITIONAL_METADATA>",
  "The current local time is: 2026-12-18T19:38:44+09:00.",
  "</ADDITIONAL_METADATA>",
].join("\n");

describe("botReplySanitizer (NO_REPLY + leaked prompt XML guard + Rust parity)", () => {
  it("suppresses the exact screenshot NO_REPLY + user/<USER_REQUEST>/<ADDITIONAL_METADATA> watchdog leak", () => {
    expect(isSuppressedBotAssistantReply(SCREENSHOT_LEAK)).toBe(true);
    expect(couldBeSuppressedBotAssistantReplyPrefix(SCREENSHOT_LEAK)).toBe(true);
  });

  it("mirrors Rust silence.rs parity for backtick-wrapped and fenced NO_REPLY plus internal tail blocks", () => {
    for (const sample of [
      "NO_REPLY",
      "NO_REPLY.",
      "`NO_REPLY`",
      "`NO_REPLY.`",
      "```\nNO_REPLY\n```",
      "```text\nNO_REPLY\n```",
      "~~~\n  NO_REPLY  \n~~~",
      "  \n`NO_REPLY`\nuser\n<USER_REQUEST>\nhello\n</USER_REQUEST>",
      "NO_REPLY\n[GOAT watchdog: STALLED] Your worker stopped.",
      "NO_REPLY\n<remote_reports>\nLane finished\n</remote_reports>",
      "NO_REPLY\n<ADDITIONAL_METADATA>\nnow\n</ADDITIONAL_METADATA>",
      "[SILENT]\n<USER_REQUEST>\ninternal\n</USER_REQUEST>",
      "```\nNO_REPLY\n```\n[GOAT watchdog: STALLED] Your worker stopped.",
      "```text\nNO_REPLY\n```\n<remote_reports>\nLane finished\n</remote_reports>",
    ]) {
      expect(isSuppressedBotAssistantReply(sample), JSON.stringify(sample)).toBe(true);
    }
  });

  it("never drops a legitimate answer that starts with a fenced silent block followed by real prose and another code fence", () => {
    const legitimate = [
      "```text",
      "[SILENT] quiet",
      "```",
      "정상 답변입니다.",
      "```js",
      "const x = 1;",
      "```",
    ].join("\n");
    expect(isSuppressedBotAssistantReply(legitimate)).toBe(false);
    expect(couldBeSuppressedBotAssistantReplyPrefix(legitimate)).toBe(false);
  });

  it("never re-exposes stripped watchdog blocks during inline metadata streaming, repeated user/<USER_REQUEST> streaming, or inline NO_REPLY+user+<USER_REQUEST> streaming", () => {
    const base = [
      "빌드 확인 완료했습니다.",
      "user",
      "<USER_REQUEST>",
      "[GOAT watchdog: STALLED] internal",
      "</USER_REQUEST>",
      "",
    ].join("\n");
    const inlineMeta = "<ADDITIONAL_METADATA>now</ADDITIONAL_METADATA>";
    for (let len = 1; len <= inlineMeta.length; len++) {
      expect(sanitizeBotAssistantText(base + inlineMeta.slice(0, len)), `inlineMeta len=${len}`).toBe("빌드 확인 완료했습니다.");
    }
    const repeatedUserReq = "user\n<USER_REQUEST>\nsecond\n</USER_REQUEST>";
    for (let len = 1; len <= repeatedUserReq.length; len++) {
      expect(sanitizeBotAssistantText(base + repeatedUserReq.slice(0, len)), `repeatedUserReq len=${len}`).toBe("빌드 확인 완료했습니다.");
    }
    const inlineNoReply = "NO_REPLY\nuser\n<USER_REQUEST>[GOAT watchdog: STALLED] internal</USER_REQUEST>";
    for (let len = "NO_REPLY\nuser\n<USER_REQUEST>".length; len <= inlineNoReply.length; len++) {
      expect(isSuppressedBotAssistantReply(inlineNoReply.slice(0, len)), `inlineNoReply len=${len}`).toBe(true);
      expect(couldBeSuppressedBotAssistantReplyPrefix(inlineNoReply.slice(0, len)), `inlineNoReply stream len=${len}`).toBe(true);
    }
  });

  it("holds streaming prefixes of NO_REPLY + internal echo without releasing early, while releasing real replies immediately", () => {
    for (const prefix of [
      "NO_REPLY\nu",
      "NO_REPLY\nuser",
      "NO_REPLY\nuser\n<USER",
      "NO_REPLY\n<USER_REQUEST>\n[GOAT watchdog:",
      "NO_REPLY\n[GOAT watch",
      "`NO_REP",
      "`NO_REPLY`",
      "```\nNO_REP",
      "```text\nNO_REPLY\n``",
    ]) {
      expect(couldBeSuppressedBotAssistantReplyPrefix(prefix), JSON.stringify(prefix)).toBe(true);
    }
    for (const real of [
      "NO_REPLY: actually here is the real answer.",
      "NO_REPLY\n실제 답변입니다.",
      "NO_REPLY\n<USER_REQUEST>hi</USER_REQUEST>\n정상 답변입니다.",
      "<USER_REQUEST> is the element that wraps your input.\nHere is how it works.",
      "`NO_REPLY` is a sentinel string.",
      "```ts\nconst marker = 'NO_REPLY';\n```",
      "Here is the summary.",
    ]) {
      expect(isSuppressedBotAssistantReply(real), JSON.stringify(real)).toBe(false);
      expect(couldBeSuppressedBotAssistantReplyPrefix(real), JSON.stringify(real)).toBe(false);
    }
  });

  it("never re-exposes a stripped <USER_REQUEST> watchdog block while a subsequent <ADDITIONAL_METADATA> tag streams in partially", () => {
    const base = [
      "빌드 확인 완료했습니다.",
      "user",
      "<USER_REQUEST>",
      "[GOAT watchdog: STALLED] internal",
      "</USER_REQUEST>",
      "",
    ].join("\n");
    const tag = "<ADDITIONAL_METADATA>";
    for (let len = 1; len <= tag.length; len++) {
      const partial = base + tag.slice(0, len);
      expect(sanitizeBotAssistantText(partial), `partial len=${len}`).toBe("빌드 확인 완료했습니다.");
    }
  });

  it("strips trailing leaked <USER_REQUEST>/<ADDITIONAL_METADATA> blocks while preserving prose mentions and code-fenced XML examples", () => {
    const withLeak = [
      "작업 완료했습니다.",
      "",
      "user",
      "<USER_REQUEST>",
      "[GOAT watchdog: SILENT_DEATH] internal",
      "</USER_REQUEST>",
      "<ADDITIONAL_METADATA>",
      "The current local time is: 2026-12-18T19:38:44+09:00.",
      "</ADDITIONAL_METADATA>",
    ].join("\n");
    expect(sanitizeBotAssistantText(withLeak)).toBe("작업 완료했습니다.");
    expect(isSuppressedBotAssistantReply(withLeak)).toBe(false);

    const proseMention = "<USER_REQUEST> is the element that wraps your input.\nHere is how it works.";
    expect(sanitizeBotAssistantText(proseMention)).toBe(proseMention);

    const fencedExample = [
      "Here is an XML example:",
      "```xml",
      "<USER_REQUEST>",
      "hello",
      "</USER_REQUEST>",
      "```",
    ].join("\n");
    expect(sanitizeBotAssistantText(fencedExample)).toBe(fencedExample);
  });

  it("stays linear O(N) on thousands of repeated XML lines followed by valid prose", () => {
    const repeated = "<USER_REQUEST>x</USER_REQUEST>\n".repeat(4000) + "valid response";
    const start = performance.now();
    expect(sanitizeBotAssistantText(repeated)).toBe(repeated);
    expect(isSuppressedBotAssistantReply(repeated)).toBe(false);
    expect(performance.now() - start).toBeLessThan(150);
  });

  it("holds every single character prefix through projectGoat2Thread streaming for inline, chained, and user+watchdog silent leaks while releasing real prose", () => {
    const silentLeaks = [
      "NO_REPLY\n<USER_REQUEST>test content</USER_REQUEST>",
      "NO_REPLY\n<remote_reports>test report</remote_reports>",
      "NO_REPLY\nuser\n<USER_REQUEST>\n[GOAT watchdog: STALLED] example\n</USER_REQUEST>\n<remote_reports>chained report</remote_reports>",
      "NO_REPLY\nuser\n[GOAT watchdog: SILENT_DEATH] Your worker stopped.",
      "```\nNO_REPLY\n```\n<remote_reports>fenced report</remote_reports>",
    ];
    for (const full of silentLeaks) {
      for (let len = 1; len <= full.length; len++) {
        const prefix = full.slice(0, len);
        const projected = projectGoat2Thread({
          threadId: "t",
          lines: [],
          streaming: { live: prefix },
          isBotThread: true,
        });
        const assistantTexts = projected.visibleTurnItems
          .filter(({ item }) => item.type === "assistant_message")
          .map(({ item }) => (item.type === "assistant_message" ? item.text : ""));
        expect(assistantTexts, `leaked at len=${len} for ${JSON.stringify(prefix)}`).toEqual([]);
      }
    }

    // Real user-facing prose after NO_REPLY still releases immediately.
    const realProse = projectGoat2Thread({
      threadId: "t",
      lines: [],
      streaming: { live: "NO_REPLY\n실제 답변입니다." },
      isBotThread: true,
    });
    expect(
      realProse.visibleTurnItems
        .filter(({ item }) => item.type === "assistant_message")
        .map(({ item }) => (item.type === "assistant_message" ? item.text : "")),
    ).toEqual(["NO_REPLY\n실제 답변입니다."]);
  });
});

describe("botReplySanitizer: closed internal blocks before an answer (verifier findings on #6384)", () => {
  it("strips a leading NO_REPLY and the closed watchdog block, keeping only the answer after it", () => {
    const text = "NO_REPLY\n<USER_REQUEST>\n[GOAT watchdog: STALLED] internal\n</USER_REQUEST>\nThe result is ready.";
    expect(sanitizeBotAssistantText(text)).toBe("The result is ready.");
    expect(isSuppressedBotAssistantReply(text)).toBe(false);
    expect(couldBeSuppressedBotAssistantReplyPrefix(text)).toBe(false);
  });

  it("hides a GOAT wake after a space behind the tag at every streamed length", () => {
    const text = "NO_REPLY\n<USER_REQUEST> [GOAT watchdog: STALLED] internal</USER_REQUEST>";
    expect(isSuppressedBotAssistantReply(text)).toBe(true);
    for (let len = 1; len <= text.length; len++) {
      expect(couldBeSuppressedBotAssistantReplyPrefix(text.slice(0, len)), `len=${len}`).toBe(true);
    }
  });

  const FENCE = "\u0060".repeat(3);
  // Second Web re-audit on #6384: the shared @goat2/client stripLeadingNoReplyEcho (host twin: stream_visible_start).
  const answered: ReadonlyArray<readonly [string, string]> = [
    [
      `${FENCE}text\nNO_REPLY\n${FENCE}\n<USER_REQUEST>\n[GOAT watchdog: STALLED] internal\n</USER_REQUEST>\nThe result is ready.`,
      "fenced marker",
    ],
    ["NO_REPLY\nuser\n<USER_REQUEST>\n[GOAT watchdog: STALLED] internal\n</USER_REQUEST> The result is ready.", "same-line answer"],
    ["NO_REPLY\n<remote_reports>internal</remote_reports>\nThe result is ready.", "remote reports"],
  ];
  for (const [text, name] of answered) {
    it(`shows only the answer after a placeholder and internal blocks: ${name}`, () => {
      expect(sanitizeBotAssistantText(text)).toBe("The result is ready.");
      expect(isSuppressedBotAssistantReply(text)).toBe(false);
      expect(couldBeSuppressedBotAssistantReplyPrefix(text)).toBe(false);
      for (let len = 1; len <= text.length; len++) {
        const prefix = text.slice(0, len);
        if (couldBeSuppressedBotAssistantReplyPrefix(prefix)) continue;
        expect(sanitizeBotAssistantText(prefix), `len=${len}`).not.toContain("internal");
      }
    });
  }

  // v4 re-audit: a whole envelope with the answer after it on one line.
  for (const text of [
    "NO_REPLY\n<remote_reports>PrivateMarker</remote_reports> 정상 응답입니다.",
    "NO_REPLY\nuser\n<USER_REQUEST>PrivateMarker</USER_REQUEST> 정상 응답입니다.",
  ]) {
    it(`shows only the answer after a one-line envelope: ${JSON.stringify(text)}`, () => {
      expect(sanitizeBotAssistantText(text)).toBe("정상 응답입니다.");
      expect(isSuppressedBotAssistantReply(text)).toBe(false);
      for (let len = 1; len <= text.length; len++) {
        const prefix = text.slice(0, len);
        if (couldBeSuppressedBotAssistantReplyPrefix(prefix)) continue;
        const shown = sanitizeBotAssistantText(prefix);
        expect(shown, `len=${len}`).not.toContain("PrivateMarker");
        expect(shown, `len=${len}`).not.toContain("NO_REPLY");
      }
    });
  }

  it("unwraps legacy Aside/Anthropic citation XML tags while preserving code blocks and inline code", () => {
    expect(
      sanitizeBotAssistantText(
        '필름 가운데에 선이 보여도 바로 떼지 마. <citation refs="z59M_JCArcmBhJuGgJBsV">시간이 지나면 보통 옅어진다</citation>고 삼성이 안내하고 있어.',
      ),
    ).toBe("필름 가운데에 선이 보여도 바로 떼지 마. 시간이 지나면 보통 옅어진다고 삼성이 안내하고 있어.");

    const withCode =
      '```xml\n<citation refs="a">keep</citation>\n```\ninline `<cite index="1">keep</cite>` and <antml:cite index="2">shown</antml:cite>';
    expect(sanitizeBotAssistantText(withCode)).toBe(
      '```xml\n<citation refs="a">keep</citation>\n```\ninline `<cite index="1">keep</cite>` and shown',
    );
  });
});
