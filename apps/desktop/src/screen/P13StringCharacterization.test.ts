import { test } from "node:test";
import { strict as assert } from "node:assert";
import { latin1, Lexer } from "./PdfTextParse.ts";
import { splitRichTextRuns } from "./ScreenTabRichInput.ts";

test("latin1 chunk boundaries and PDF names retain all bytes and escapes", () => {
  for (const n of [0, 1, 8191, 8192, 8193, 65537]) {
    const bytes = Uint8Array.from({ length: n }, (_, i) => i % 256);
    assert.equal(latin1(bytes), Buffer.from(bytes).toString("latin1"));
  }
  assert.deepEqual(new Lexer(Buffer.from("/a#20b#FF", "latin1")).next(), { t: "name", v: "a b\u00ff" });
  assert.deepEqual(new Lexer(Buffer.from("/" + "a".repeat(400), "latin1")).next(), { t: "name", v: "a".repeat(256) });
});

test("rich input preserves UTF-16 text runs at control boundaries", () => {
  assert.deepEqual(splitRichTextRuns("", { translateEnter: true }), []);
  const text = "😀\ud800" + "x".repeat(50000) + "\udc00";
  assert.deepEqual(splitRichTextRuns(text + "\n" + text, { translateEnter: true }), [
    { kind: "text", text }, { kind: "key", key: "Enter" }, { kind: "text", text },
  ]);
});
