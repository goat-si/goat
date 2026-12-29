import { describe, expect, it } from "vitest";
import {
  canUnwrapPastedTextInline,
  classifyComposerPaste,
  COMPOSER_PASTE_COLLAPSE_MIN_BYTES,
  COMPOSER_PASTE_COLLAPSE_MIN_LINES,
  COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS,
  COMPOSER_PASTE_MAX_INPUT_CHARS,
  countPastedTextLines,
  isSinglePastedUrl,
  sanitizePastedText,
  unwrapPastedTextInline,
  wouldComposerPasteExceedLimit,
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

  it("collapses at exact 25-line threshold while ignoring a single trailing newline", () => {
    expect(COMPOSER_PASTE_COLLAPSE_MIN_LINES).toBe(25);
    const lines24 = Array.from({ length: 24 }, (_, i) => `line ${i + 1}`).join("\n");
    expect(countPastedTextLines(lines24)).toBe(24);
    expect(countPastedTextLines(`${lines24}\n`)).toBe(24);
    expect(classifyComposerPaste({ text: `${lines24}\n`, canAttach: true })).toMatchObject({
      disposition: "inline",
      reason: "below_threshold",
      lineCount: 24,
    });

    const lines25 = Array.from({ length: 25 }, (_, i) => `line ${i + 1}`).join("\r\n");
    expect(classifyComposerPaste({ text: lines25, canAttach: true })).toMatchObject({
      disposition: "attachment",
      reason: "line_threshold",
      lineCount: 25,
    });
  });

  it("applies smart bypasses for manual Shift paste, single URLs, code blocks, and unavailable attachments", () => {
    const text = "x".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES + 100);
    const url = "https://example.com/path?q=" + "a".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES);
    expect(isSinglePastedUrl(url)).toBe(true);
    expect(isSinglePastedUrl("https://a.example\nhttps://b.example")).toBe(false);
    for (const [input, reason] of [
      [{ text, canAttach: true, bypass: true }, "manual_bypass"],
      [{ text: url, canAttach: true }, "single_url"],
      [{ text, canAttach: true, inCodeBlock: true }, "inside_code_block"],
      [{ text, canAttach: false }, "attachments_unavailable"],
    ] as const) {
      expect(classifyComposerPaste(input)).toMatchObject({ disposition: "inline", reason });
    }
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

describe("pasted text limits", () => {
  it("unwraps pasted text inline with 25K and 120K safety caps", () => {
    expect(canUnwrapPastedTextInline(COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS)).toBe(true);
    expect(canUnwrapPastedTextInline(COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS + 1)).toBe(false);

    const atSelection = unwrapPastedTextInline({
      currentText: "before [chip] after",
      pasteText: "UNWRAPPED",
      selection: { start: 7, end: 13 },
    });
    expect(atSelection).toEqual({
      ok: true,
      text: "before UNWRAPPED after",
      cursor: 16,
    });

    expect(
      unwrapPastedTextInline({
        currentText: "",
        pasteText: "x".repeat(COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS + 1),
      }),
    ).toEqual({ ok: false, reason: "too_large_for_inline" });

    expect(
      unwrapPastedTextInline({
        currentText: "a".repeat(COMPOSER_PASTE_MAX_INPUT_CHARS - 5),
        pasteText: "1234567890",
      }),
    ).toEqual({ ok: false, reason: "exceeds_input_limit" });
  });

  it("accounts for replaced text at the input limit", () => {
    expect(
      wouldComposerPasteExceedLimit({
        valueLength: 100,
        selection: { start: 10, end: 20 },
        textLength: 31,
        maxLength: 120,
      }),
    ).toBe(true);
  });
});
