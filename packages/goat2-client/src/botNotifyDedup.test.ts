import { describe, expect, it, vi } from "vitest";
import {
  botNoReplyEchoAnswerStart,
  couldBeBotNoReplyPlaceholderPrefix,
  isBotNoReplyPlaceholder,
  stripLeadingNoReplyEcho,
} from "./botNotifyDedup.ts";
import parityVectors from "./botNotifyDedup.parity.json" with { type: "json" };

// The vectors goat2-host-kit runs too (crates/goat2-thread-store/src/fold/silence_echo_tests.rs
// `shared_rust_ts_parity_vectors`): Rust and TypeScript answer the same for every one.
type ParityVectors = {
  placeholder: ReadonlyArray<readonly [string, boolean]>;
  holdPrefix: ReadonlyArray<readonly [string, boolean]>;
  answerAfterEcho: ReadonlyArray<readonly [string, string]>;
};
const PARITY = parityVectors as unknown as ParityVectors;

describe("shared Rust/TS no-reply vectors (botNotifyDedup.parity.json)", () => {
  it("isBotNoReplyPlaceholder matches goat2-host-kit is_no_reply_placeholder", () => {
    expect(PARITY.placeholder.length).toBeGreaterThan(50);
    for (const [input, expected] of PARITY.placeholder) {
      expect(isBotNoReplyPlaceholder(input), JSON.stringify(input)).toBe(expected);
    }
  });

  it("couldBeBotNoReplyPlaceholderPrefix matches goat2-host-kit could_be_no_reply_placeholder_prefix", () => {
    expect(PARITY.holdPrefix.length).toBeGreaterThan(50);
    for (const [input, expected] of PARITY.holdPrefix) {
      expect(couldBeBotNoReplyPlaceholderPrefix(input), JSON.stringify(input)).toBe(expected);
    }
  });

  it("stripLeadingNoReplyEcho matches goat2-host-kit stream_visible_start", () => {
    expect(PARITY.answerAfterEcho.length).toBeGreaterThan(10);
    for (const [input, expected] of PARITY.answerAfterEcho) {
      expect(stripLeadingNoReplyEcho(input), JSON.stringify(input)).toBe(expected);
      expect(input.slice(botNoReplyEchoAnswerStart(input)), JSON.stringify(input)).toBe(expected);
    }
  });

  it("never shows the bug report's leaked NO_REPLY echo, streamed in any two pieces", () => {
    // Bug report 2026-12-18: NO_REPLY, then the agent's own template of the next prompt (GOAT's watchdog wake inside).
    const leaked =
      "NO_REPLY\nuser\n<USER_REQUEST>\n[GOAT watchdog: SILENT_DEATH] Your worker stopped without reporting a result.\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nlocal time\n</ADDITIONAL_METADATA>";
    expect(isBotNoReplyPlaceholder(leaked)).toBe(true);
    for (let i = 1; i <= leaked.length; i++) {
      expect(couldBeBotNoReplyPlaceholderPrefix(leaked.slice(0, i)), `prefix of ${i}`).toBe(true);
    }
  });
});

// Verifier findings on #6384 (Web display): a fenced marker, an answer on the line of a closing tag, and <remote_reports>.
const FENCE = "\u0060".repeat(3);
const WATCHDOG_BLOCK = "<USER_REQUEST>\n[GOAT watchdog: STALLED] internal\n</USER_REQUEST>";
const ANSWER_AFTER_ECHO_CASES: ReadonlyArray<readonly [string, string, string]> = [
  ["fenced marker", `${FENCE}text\nNO_REPLY\n${FENCE}\n${WATCHDOG_BLOCK}\nThe result is ready.`, "The result is ready."],
  ["answer on the closing tag's line", "NO_REPLY\nuser\n<USER_REQUEST>\ninternal\n</USER_REQUEST> The result is ready.", "The result is ready."],
  ["remote reports", "NO_REPLY\n<remote_reports>internal</remote_reports>\nThe result is ready.", "The result is ready."],
  // v4 re-audit: a whole envelope with the answer after it on one line.
  ["remote reports and the answer on one line", "NO_REPLY\n<remote_reports>internal</remote_reports> 정상 응답입니다.", "정상 응답입니다."],
  ["role, request and the answer on one line", "NO_REPLY\nuser\n<USER_REQUEST>internal</USER_REQUEST> 정상 응답입니다.", "정상 응답입니다."],
];

describe("stripLeadingNoReplyEcho (verifier findings on #6384)", () => {
  for (const [name, text, answer] of ANSWER_AFTER_ECHO_CASES) {
    it(`keeps only the answer after a placeholder and its leaked echo: ${name}`, () => {
      expect(isBotNoReplyPlaceholder(text)).toBe(false);
      expect(stripLeadingNoReplyEcho(text)).toBe(answer);
    });

    it(`never shows the echo while it streams in: ${name}`, () => {
      for (let len = 1; len <= text.length; len++) {
        const prefix = text.slice(0, len);
        if (couldBeBotNoReplyPlaceholderPrefix(prefix)) continue;
        const shown = stripLeadingNoReplyEcho(prefix);
        expect(shown, `len=${len}`).not.toContain("internal");
        expect(answer.startsWith(shown), `len=${len}`).toBe(true);
      }
    });
  }

  it("leaves text with no leading placeholder and echo as it is", () => {
    for (const text of [
      "The result is ready.",
      "NO_REPLY",
      "NO_REPLY\nActually, the build passed.",
      "NO_REPLY\n<USER_REQUEST> is the tag used for input.\nHere is the explanation.",
      `${FENCE}\nNO_REPLY\nreal code\n${FENCE}\n<USER_REQUEST>x</USER_REQUEST>\nanswer`,
    ]) {
      expect(stripLeadingNoReplyEcho(text)).toBe(text);
      expect(botNoReplyEchoAnswerStart(text)).toBe(0);
    }
  });
});

// Long whole placeholders: arbitrary wrapping, separators and whitespace runs, Korean, and `[SILENT] ...`.
const LONG_PLACEHOLDERS = [
  `no${" ".repeat(5000)}response`,
  `no${"_-".repeat(2500)}reply`,
  `${"*(".repeat(2500)}No final message${".".repeat(5000)}`,
  `${"\u3000".repeat(3000)}응답${"\u00a0".repeat(3000)}없음${"。".repeat(3000)}`,
  `[SILENT] ${"quiet day, nothing to say. ".repeat(400)}`,
];

const LONG_ANSWERS = [
  "Here is what I found in the logs: the deploy finished at 10:42 and every check passed. ".repeat(600),
  "응답이 늦어서 미안해요. 요청하신 내용을 정리하면 다음과 같아요. ".repeat(600),
  `**No response yet from the staging server**, so I retried. ${"Details follow. ".repeat(3000)}`,
  `${"😀".repeat(40)} answer ${"🎉".repeat(20000)}`,
  `\`NO_REPLY\` ${"code line();\n".repeat(4000)}`,
  // A placeholder line, then a long real answer (no leaked turn echo): released after its first line.
  `NO_REPLY\n${"Here is the real answer after all. ".repeat(3000)}`,
];

// The hot callers (web BotChat.tsx) run the hold on every streamed
// delta, so an ordinary answer must be rejected after bounded work on its start. Counts per-character steps and
// whole-text string operations through spies restored after each measurement; no timing.
function measureHoldWork(text: string): { held: boolean; steps: number; wholeTextOps: number } {
  const LONG = 256;
  const spies = {
    charCodeAt: vi.spyOn(String.prototype, "charCodeAt"),
    regexTest: vi.spyOn(RegExp.prototype, "test"),
    toLowerCase: vi.spyOn(String.prototype, "toLowerCase"),
    split: vi.spyOn(String.prototype, "split"),
    replace: vi.spyOn(String.prototype, "replace"),
  };
  try {
    const held = couldBeBotNoReplyPlaceholderPrefix(text);
    const longThis = (contexts: unknown[]) => contexts.filter((self) => String(self).length > LONG).length;
    return {
      held,
      steps: spies.charCodeAt.mock.calls.length + spies.regexTest.mock.calls.length,
      wholeTextOps:
        longThis(spies.toLowerCase.mock.contexts) + longThis(spies.split.mock.contexts) + longThis(spies.replace.mock.contexts),
    };
  } finally {
    for (const spy of Object.values(spies)) spy.mockRestore();
  }
}

describe("couldBeBotNoReplyPlaceholderPrefix on long text", () => {
  it("holds long whole placeholders and releases long answers", () => {
    for (const text of LONG_PLACEHOLDERS) {
      expect(isBotNoReplyPlaceholder(text), JSON.stringify(text.slice(0, 40))).toBe(true);
      expect(couldBeBotNoReplyPlaceholderPrefix(text), JSON.stringify(text.slice(0, 40))).toBe(true);
    }
    for (const text of LONG_ANSWERS) {
      expect(isBotNoReplyPlaceholder(text), JSON.stringify(text.slice(0, 40))).toBe(false);
      expect(couldBeBotNoReplyPlaceholderPrefix(text), JSON.stringify(text.slice(0, 40))).toBe(false);
    }
  });

  it("rejects a long answer after bounded work on its start", () => {
    for (const text of LONG_ANSWERS) {
      const work = measureHoldWork(text);
      expect(work.held).toBe(false);
      expect(work.wholeTextOps, JSON.stringify(text.slice(0, 40))).toBe(0);
      expect(work.steps, JSON.stringify(text.slice(0, 40))).toBeLessThanOrEqual(256);
    }
  });

  it("does the same work however long the answer grows", () => {
    const delta = "Streaming answer text that keeps growing with every delta. ";
    const short = measureHoldWork(delta.repeat(10));
    const long = measureHoldWork(delta.repeat(10000));
    expect(long.steps).toBe(short.steps);
    expect(long.wholeTextOps).toBe(0);
  });
});
