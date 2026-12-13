import assert from "node:assert/strict";
import test from "node:test";
import type { ClipboardItem } from "electron";
import {
  copyDictationHiddenFromHistory,
  electronOsClipboardMime,
  MACOS_STEALTH_PASTEBOARD_MARKERS,
  parseStealthClipboardWritePayload,
} from "./stealthPasteboard.ts";

class FakeClipboardItem {
  readonly entries: Record<string, string | Blob>;
  constructor(entries: Record<string, string | Blob>) {
    this.entries = entries;
  }
}

function fakeDeps(platform: string) {
  const writes: FakeClipboardItem[][] = [];
  return {
    writes,
    deps: {
      write: async (items: ClipboardItem[]) => {
        writes.push(items as unknown as FakeClipboardItem[]);
      },
      createItem: (entries: Record<string, string | Blob>) => new FakeClipboardItem(entries) as unknown as ClipboardItem,
      platform,
    },
  };
}

test("parseStealthClipboardWritePayload accepts only non-empty bounded text", () => {
  assert.equal(parseStealthClipboardWritePayload(null), null);
  assert.equal(parseStealthClipboardWritePayload([]), null);
  assert.equal(parseStealthClipboardWritePayload({ text: "   " }), null);
  assert.equal(parseStealthClipboardWritePayload({ text: "x".repeat(128 * 1024 + 1) }), null);
  assert.deepEqual(parseStealthClipboardWritePayload({ text: "hello voice", extra: 1 }), { text: "hello voice" });
});

test("macOS: one atomic write with the text and all three nspasteboard markers", async () => {
  const { writes, deps } = fakeDeps("darwin");
  const result = await copyDictationHiddenFromHistory({ text: "dictated command" }, deps);
  assert.deepEqual(result, { written: true, markersApplied: [...MACOS_STEALTH_PASTEBOARD_MARKERS], stealthSupported: true });
  assert.equal(writes.length, 1);
  assert.equal(writes[0]?.length, 1);
  const entries = writes[0]?.[0]?.entries ?? {};
  assert.equal(entries["text/plain"], "dictated command");
  for (const uti of MACOS_STEALTH_PASTEBOARD_MARKERS) {
    assert.ok(entries[electronOsClipboardMime(uti)] instanceof Blob, uti);
  }
});

test("other platforms never touch the clipboard (a plain write would land in clipboard history)", async () => {
  for (const platform of ["linux", "win32"]) {
    const { writes, deps } = fakeDeps(platform);
    assert.deepEqual(await copyDictationHiddenFromHistory({ text: "dictation" }, deps), {
      written: false,
      markersApplied: [],
      stealthSupported: false,
    });
    assert.equal(writes.length, 0);
  }
});
