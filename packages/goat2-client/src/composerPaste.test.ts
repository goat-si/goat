import { describe, expect, it } from "vitest";
import {
  buildPastedTextChipMeta,
  canUnwrapPastedTextInline,
  classifyComposerPaste,
  COMPOSER_PASTE_COLLAPSE_MIN_BYTES,
  COMPOSER_PASTE_COLLAPSE_MIN_LINES,
  COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS,
  COMPOSER_PASTE_MAX_INPUT_CHARS,
  countPastedTextLines,
  estimatePastedTextTokens,
  extractPastedTextPreview,
  formatComposerByteSize,
  isSinglePastedUrl,
  nextPastedTextFileName,
  replaceComposerTextSelection,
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
    expect(
      classifyComposerPaste({
        text: "a".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES - 1),
        canAttach: true,
      }),
    ).toMatchObject({ disposition: "inline", reason: "below_threshold" });

    expect(
      classifyComposerPaste({
        text: "a".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES),
        canAttach: true,
      }),
    ).toMatchObject({ disposition: "attachment", reason: "byte_threshold" });

    // 1,707 Korean chars = 5,121 UTF-8 bytes >= 5,120 even though UTF-16 length is only 1,707.
    const korean = "가".repeat(1_707);
    expect(korean.length).toBeLessThan(COMPOSER_PASTE_COLLAPSE_MIN_BYTES);
    expect(utf8Length(korean)).toBeGreaterThanOrEqual(COMPOSER_PASTE_COLLAPSE_MIN_BYTES);
    expect(
      classifyComposerPaste({
        text: korean,
        canAttach: true,
      }),
    ).toMatchObject({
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
    const longText = "x".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES + 100);
    expect(classifyComposerPaste({ text: longText, canAttach: true, bypass: true })).toMatchObject({
      disposition: "inline",
      reason: "manual_bypass",
    });

    const longUrl = `https://example.com/path?q=${"a".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES)}`;
    expect(isSinglePastedUrl(longUrl)).toBe(true);
    expect(classifyComposerPaste({ text: longUrl, canAttach: true })).toMatchObject({
      disposition: "inline",
      reason: "single_url",
    });
    expect(isSinglePastedUrl("https://a.example\nhttps://b.example")).toBe(false);

    expect(
      classifyComposerPaste({ text: longText, canAttach: true, inCodeBlock: true }),
    ).toMatchObject({
      disposition: "inline",
      reason: "inside_code_block",
    });

    expect(classifyComposerPaste({ text: longText, canAttach: false })).toMatchObject({
      disposition: "inline",
      reason: "attachments_unavailable",
    });
  });

  it("enforces 120K input limit override even for short snippets, single URLs, or code blocks", () => {
    const snippet = "short text";
    expect(
      classifyComposerPaste({
        text: snippet,
        canAttach: true,
        currentDraftChars: COMPOSER_PASTE_MAX_INPUT_CHARS - 2,
        selectionChars: 0,
      }),
    ).toMatchObject({
      disposition: "attachment",
      reason: "input_limit",
      exceedsInputLimit: true,
    });

    expect(
      classifyComposerPaste({
        text: "https://example.com/very-important",
        canAttach: true,
        inCodeBlock: true,
        wouldExceedInputLimit: true,
      }),
    ).toMatchObject({
      disposition: "attachment",
      reason: "input_limit",
      exceedsInputLimit: true,
    });

    expect(
      classifyComposerPaste({
        text: snippet,
        canAttach: false,
        wouldExceedInputLimit: true,
      }),
    ).toMatchObject({
      disposition: "inline",
      reason: "input_limit_unavailable",
      exceedsInputLimit: true,
    });
  });

  it("strips BOM, normalizes line endings, and strips hidden bidi/tag characters", () => {
    const raw = "\uFEFFhello\u202Eworld\r\nline 2\u{E0001}ok";
    const result = sanitizePastedText(raw);
    expect(result.text).toBe("helloworld\nline 2ok");
    expect(result.strippedHiddenChars).toBe(2);
  });
});

describe("pasted text chip metadata, naming, and 1-click reverse inline unwrap", () => {
  it("generates sequential case-insensitive pasted-text filenames and deterministic metadata", () => {
    expect(nextPastedTextFileName([])).toBe("pasted-text.txt");
    expect(nextPastedTextFileName(["PASTED-TEXT.TXT"])).toBe("pasted-text-2.txt");
    expect(nextPastedTextFileName(["pasted-text.txt", "pasted-text-2.txt"])).toBe("pasted-text-3.txt");

    const meta = buildPastedTextChipMeta("\n\n  TypeError: boom   at foo.ts:12  \nsecond line\n", [
      "pasted-text.txt",
    ]);
    expect(meta.fileName).toBe("pasted-text-2.txt");
    expect(meta.preview).toBe("TypeError: boom at foo.ts:12");
    expect(meta.lineCount).toBe(4);
    expect(meta.estimatedTokens).toBe(estimatePastedTextTokens(meta.byteLength));
    expect(meta.canInlineUnwrap).toBe(true);
    expect(meta.contentHash.length).toBeGreaterThan(0);
    expect(formatComposerByteSize(512)).toBe("512 B");
    expect(formatComposerByteSize(5120)).toBe("5 KB");
    expect(extractPastedTextPreview("a".repeat(200), 20)).toBe(`${"a".repeat(20)}…`);
  });

  it("unwraps pasted text inline with 25K and 120K safety caps", () => {
    expect(canUnwrapPastedTextInline(COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS)).toBe(true);
    expect(canUnwrapPastedTextInline(COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS + 1)).toBe(false);

    const appended = unwrapPastedTextInline({
      currentText: "Check this log:",
      pasteText: "ERR 1\nERR 2",
    });
    expect(appended).toEqual({
      ok: true,
      text: "Check this log:\n\nERR 1\nERR 2",
      cursor: "Check this log:\n\nERR 1\nERR 2".length,
    });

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

  it("provides pure selection replacement and limit helpers shared by Web and Mobile", () => {
    expect(
      replaceComposerTextSelection({
        value: "hello world",
        selection: { start: 6, end: 11 },
        text: "goat",
      }),
    ).toEqual({ value: "hello goat", cursor: 10 });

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
