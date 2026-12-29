import { describe, expect, it } from "vitest";
import {
  classifyComposerPaste,
  COMPOSER_PASTE_COLLAPSE_MIN_BYTES,
  COMPOSER_PASTE_MAX_INPUT_CHARS,
  sanitizePastedText,
} from "./composerPaste.ts";
import { utf8Length } from "./terminalChatBridge.ts";

describe("utf8Length surrogate-pair accuracy", () => {
  it("computes exact UTF-8 byte counts for ASCII, Korean, emoji surrogate pairs, and lone surrogates", () => {
    expect(utf8Length("")).toBe(0);
    expect(utf8Length("hello")).toBe(5);
    // 5 Korean chars (5 * 3 = 15) + 2 spaces (2) + "123" (3) = 20 bytes
    expect(utf8Length("한글 테스트 123")).toBe(20);
    // 2x 4-byte emoji (8) + 4x 4-byte family + 3x 3-byte ZWJ (16 + 9 = 25) = 33 bytes
    expect(utf8Length("🚀🔥👨‍👩‍👧‍👦")).toBe(33);
    // Lone high/low surrogates each encode as U+FFFD (3 bytes): 6 + 3 + 6 + 3 + 3 = 21 bytes
    expect(utf8Length("prefix\uD800middle\uDFFFend")).toBe(21);
    expect(utf8Length("가".repeat(2_000))).toBe(6_000);
  });
});

describe("composerPaste classification and thresholds", () => {
  it("collapses at exact 5 KiB UTF-8 byte boundary including multibyte Korean/CJK text", () => {
    expect(COMPOSER_PASTE_COLLAPSE_MIN_BYTES).toBe(5 * 1024);
    const paste = (bytes: number) => classifyComposerPaste({ text: "a".repeat(bytes), canAttach: true });
    expect(paste(5119)).toMatchObject({ disposition: "inline", reason: "below_threshold" });
    expect(paste(5120)).toMatchObject({ disposition: "attachment", reason: "byte_threshold" });

    // 1,707 Korean chars = 5,121 UTF-8 bytes >= 5,120 even though UTF-16 length is only 1,707.
    const korean = "가".repeat(1_707);
    expect(korean.length).toBeLessThan(COMPOSER_PASTE_COLLAPSE_MIN_BYTES);
    expect(utf8Length(korean)).toBeGreaterThanOrEqual(COMPOSER_PASTE_COLLAPSE_MIN_BYTES);
    expect(classifyComposerPaste({ text: korean, canAttach: true })).toMatchObject({
      disposition: "attachment",
      reason: "byte_threshold",
      byteLength: 5_121,
      charCount: 1_707,
    });
  });

  it("enforces 120K input limit override even for short snippets, single URLs, or code blocks", () => {
    const text = "short text";
    for (const input of [
      { text, canAttach: true, currentDraftChars: COMPOSER_PASTE_MAX_INPUT_CHARS - 2, selectionChars: 0 },
      { text: "https://example.com/very-important", canAttach: true, inCodeBlock: true, wouldExceedInputLimit: true },
    ]) {
      expect(classifyComposerPaste(input)).toMatchObject({
        disposition: "attachment", reason: "input_limit", exceedsInputLimit: true,
      });
    }
    expect(classifyComposerPaste({ text, canAttach: false, wouldExceedInputLimit: true })).toMatchObject({
      disposition: "inline", reason: "input_limit_unavailable", exceedsInputLimit: true,
    });
  });

  it("strips BOM, normalizes line endings, and strips hidden bidi/tag characters", () => {
    const raw = "\uFEFFhello\u202Eworld\r\nline 2\u{E0001}ok";
    const result = sanitizePastedText(raw);
    expect(result.text).toBe("helloworld\nline 2ok");
    expect(result.strippedHiddenChars).toBe(2);
  });
});
