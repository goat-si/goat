import { describe, expect, it } from "vitest";
import {
  BOT_NO_REPLY_HOLD_MAX_BYTES,
  couldBeBotNoReplyPlaceholderPrefix,
  isBotNoReplyPlaceholder,
} from "./botNotifyDedup.ts";

// Shared parity vectors mirrored identically in crates/goat2-host-kit/src/push/silence.rs.
const HOLD_PREFIX_CASES: ReadonlyArray<readonly [string, boolean]> = [
  ["", true],
  [" ", true],
  ["\n  \t", true],
  ["N", true],
  ["NO", true],
  ["NO_", true],
  ["NO_REP", true],
  ["NO_REPLY", true],
  ["  \nNO_REPLY  ", true],
  ["no_reply", true],
  ["no-reply", true],
  ["**NO_REPLY**", true],
  ["(NO_REPLY)", true],
  ["NO_REPLY.", true],
  ["No", true],
  ["No ", true],
  ["No_", true],
  ["No-", true],
  ["No response", true],
  ["No response.", true],
  ["(no response)", true],
  ["[no_response]", true],
  ["*No reply.*", true],
  ["No final message.", true],
  ["no further response", true],
  ["no reply needed", true],
  ["no response needed", true],
  ["No reply  ", true],
  ["응", true],
  ["응답", true],
  ["응답 ", true],
  ["(응답 없음)", true],
  ["답변 없음.", true],
  ["[", true],
  ["[SIL", true],
  ["[SILENT]", true],
  ["[SILENT] no changes today", true],
  [`[SILENT] ${"x".repeat(120)}`, true],
  ["nothing_to", true],
  ["nothing_to_do", true],
  ["[NOTHING_TO_DO]", true],
  ["NO_REPORT", true],
  ["(", true],
  ["**", true],
  // UTF-8 byte boundary (63 bytes <= 64 held; 66 bytes > 64 released).
  [" ".repeat(60) + "응", true],
  [" ".repeat(63) + "응", false],
  [" ".repeat(BOT_NO_REPLY_HOLD_MAX_BYTES), true],
  [" ".repeat(BOT_NO_REPLY_HOLD_MAX_BYTES + 1), false],
  // Diverging / non-placeholder prefixes must release immediately.
  ["No.", false],
  ["No!", false],
  ["No. ", false],
  ["Noted", false],
  ["Now", false],
  ["NO_PROBLEM", false],
  ["NO_REPLY: actually here is the answer", false],
  ["NO_REPLY actually", false],
  ["No response. More", false],
  ["No response from the staging server yet.", false],
  ["```\nNO_REPLY\n```", false],
  ["`NO_REPLY`", false],
  ["Status: [SILENT]", false],
  ["[SILENT]ly done", false],
  ["[silent]", false],
  ["(NO_REPORT)", false],
  ["응답이 왔어요", false],
  ["답변 드릴게요", false],
];

describe("couldBeBotNoReplyPlaceholderPrefix (Rust/TS parity vectors)", () => {
  it("matches every shared Rust/TS parity vector", () => {
    for (const [input, expected] of HOLD_PREFIX_CASES) {
      expect(couldBeBotNoReplyPlaceholderPrefix(input), JSON.stringify(input)).toBe(expected);
    }
  });

  it("holds every complete placeholder regardless of length", () => {
    const padded = `${" ".repeat(80)}NO_REPLY`;
    expect(isBotNoReplyPlaceholder(padded)).toBe(true);
    expect(couldBeBotNoReplyPlaceholderPrefix(padded)).toBe(true);
  });
});
