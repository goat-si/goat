import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import {
  classifyComposerPaste,
  COMPOSER_PASTE_COLLAPSE_MIN_BYTES,
  COMPOSER_PASTE_COLLAPSE_MIN_LINES,
  COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS,
  COMPOSER_PASTE_MAX_INPUT_CHARS,
} from "@goat2/client";

vi.mock("../lib/composerImages", () => ({
  removePersistedComposerAttachmentFile: vi.fn(() => Promise.resolve()),
}));

import { deduplicateComposerAttachments } from "./composerAttachmentDedup";
import {
  appendComposerDraftAttachments,
  clearComposerDraft,
  getComposerDraftSnapshot,
  setComposerDraftText,
  unwrapComposerDraftPastedText,
} from "./use-composer-drafts";

const DRAFT_KEY = "parity-test-draft";

afterEach(() => {
  clearComposerDraft(DRAFT_KEY);
});

describe("Mobile composer paste parity with @goat2/client", () => {
  it("matches Web threshold policy for 5 KiB UTF-8, Korean multibyte, 25 lines, and smart bypasses", () => {
    expect(
      classifyComposerPaste({
        text: "가".repeat(1_707),
        canAttach: true,
      }),
    ).toMatchObject({ disposition: "attachment", reason: "byte_threshold" });

    const lines25 = Array.from(
      { length: COMPOSER_PASTE_COLLAPSE_MIN_LINES },
      (_, i) => `row ${i + 1}`,
    ).join("\n");
    expect(
      classifyComposerPaste({ text: lines25, canAttach: true }),
    ).toMatchObject({ disposition: "attachment", reason: "line_threshold" });

    const longUrl = `https://example.com/${"x".repeat(COMPOSER_PASTE_COLLAPSE_MIN_BYTES)}`;
    expect(
      classifyComposerPaste({ text: longUrl, canAttach: true }),
    ).toMatchObject({ disposition: "inline", reason: "single_url" });
  });

  it("atomically unwraps a pasted-text draft attachment in place, prevents double-unwrap, and enforces 25K/120K caps", () => {
    setComposerDraftText(DRAFT_KEY, "before  after");
    appendComposerDraftAttachments(
      DRAFT_KEY,
      [
        {
          id: "paste-att-1",
          type: "file",
          name: "pasted-text.txt",
          mimeType: "text/plain;charset=utf-8",
          sizeBytes: 32,
          fileUri: "file:///doc/composer-attachments/paste-att-1-pasted-text.txt",
          source: { _tag: "pasted-text" },
        },
      ],
      {
        appendReference: true,
        insertion: { text: "before  after", start: 7, end: 7 },
      },
    );

    const beforeUnwrap = getComposerDraftSnapshot(DRAFT_KEY);
    expect(beforeUnwrap.attachments).toHaveLength(1);
    expect(beforeUnwrap.text).toContain("pasted-text.txt");

    // First unwrap succeeds and replaces the inline chip token right in place
    const first = unwrapComposerDraftPastedText(DRAFT_KEY, "paste-att-1", "LINE_ONE\nLINE_TWO");
    expect(first).toEqual({ ok: true });
    const afterUnwrap = getComposerDraftSnapshot(DRAFT_KEY);
    expect(afterUnwrap.attachments).toHaveLength(0);
    expect(afterUnwrap.text).toBe("before LINE_ONE\nLINE_TWO after");

    // Second call (double-tap) is idempotent and does not duplicate text
    const second = unwrapComposerDraftPastedText(DRAFT_KEY, "paste-att-1", "LINE_ONE\nLINE_TWO");
    expect(second).toEqual({ ok: false, reason: "missing" });
    expect(getComposerDraftSnapshot(DRAFT_KEY).text).toBe("before LINE_ONE\nLINE_TWO after");
  });

  it("refuses >25K unwrap, >120K draft overflow, and non-pasted file attachments without mutating draft", () => {
    setComposerDraftText(DRAFT_KEY, "a".repeat(COMPOSER_PASTE_MAX_INPUT_CHARS - 5));
    appendComposerDraftAttachments(
      DRAFT_KEY,
      [
        {
          id: "paste-overflow",
          type: "file",
          name: "pasted-text.txt",
          mimeType: "text/plain;charset=utf-8",
          sizeBytes: 100,
          fileUri: "file:///doc/composer-attachments/overflow.txt",
          source: { _tag: "pasted-text" },
        },
        {
          id: "regular-file",
          type: "file",
          name: "notes.txt",
          mimeType: "text/plain",
          sizeBytes: 20,
          fileUri: "file:///doc/composer-attachments/notes.txt",
        },
      ],
      { appendReference: false },
    );

    expect(
      unwrapComposerDraftPastedText(
        DRAFT_KEY,
        "paste-overflow",
        "x".repeat(COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS + 1),
      ),
    ).toEqual({ ok: false, reason: "too_large_for_inline" });

    expect(
      unwrapComposerDraftPastedText(DRAFT_KEY, "paste-overflow", "0123456789"),
    ).toEqual({ ok: false, reason: "exceeds_input_limit" });

    // Non-pasted regular file attachment must never be unwrapped
    expect(
      unwrapComposerDraftPastedText(DRAFT_KEY, "regular-file", "hello"),
    ).toEqual({ ok: false, reason: "missing" });

    expect(getComposerDraftSnapshot(DRAFT_KEY).attachments).toHaveLength(2);
  });

  it("deduplicates attachments through shared @goat2/client logic", () => {
    const first = {
      id: "att-1",
      type: "file" as const,
      name: "pasted-text.txt",
      mimeType: "text/plain;charset=utf-8",
      sizeBytes: 100,
      fileUri: "file:///doc/same.txt",
      source: { _tag: "pasted-text" as const },
    };
    const duplicate = { ...first, id: "att-2" };
    const result = deduplicateComposerAttachments([first], [duplicate]);
    expect(result.attachments).toHaveLength(0);
    expect(result.duplicates).toEqual([duplicate]);
  });
});
