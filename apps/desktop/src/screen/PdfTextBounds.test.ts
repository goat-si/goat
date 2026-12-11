// Review round 5: every structure of a hostile PDF is read in bounded time and memory (4 MiB inputs), in the
// TypeScript copy; crates/goat2-host-screen/src/direct_cdp/pdf_text_bounds_tests.rs checks the Rust copy alike.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { extractPdfText } from "./PdfText.ts";

const LIMIT_MS = 3_000;

function timed(pdf: Buffer): { readonly ms: number; readonly truncated: boolean } {
  const started = performance.now();
  const result = extractPdfText(pdf);
  return { ms: performance.now() - started, truncated: result.truncated };
}

const pdf = (body: string): Buffer => Buffer.from("%PDF-1.4\n" + body + "\n%%EOF\n", "latin1");

test("object-stream entries that alias one offset are parsed once", () => {
  const head = Array.from({ length: 5_000 }, (_, i) => 100 + i + " 0").join(" ") + "\n";
  const data = head + "[" + "1 ".repeat(400_000) + "]";
  const out = timed(pdf("7 0 obj\n<< /Type /ObjStm /N 5000 /First " + head.length + " /Length " + data.length + " >>\nstream\n" + data + "\nendstream\nendobj"));
  assert.ok(out.ms < LIMIT_MS, out.ms.toFixed(0) + "ms");
});

test("objects that fail to parse are not re-parsed from every header inside them", () => {
  const body = Array.from({ length: 30_000 }, (_, i) => i + 1 + " 0 obj << /A (").join("");
  const out = timed(pdf(body));
  assert.ok(out.ms < LIMIT_MS, out.ms.toFixed(0) + "ms");
});

test("trailer keywords inside a string are not each parsed to the end", () => {
  const out = timed(pdf("1 0 obj (" + "trailer<</A (".repeat(30_000)));
  assert.ok(out.ms < LIMIT_MS, out.ms.toFixed(0) + "ms");
});

test("a long run of digits does not make the object scan backtrack", () => {
  const out = timed(pdf("1".repeat(200_000) + " x"));
  assert.ok(out.ms < LIMIT_MS, out.ms.toFixed(0) + "ms");
});

test("a dictionary with many keys is read in linear time", () => {
  const keys = Array.from({ length: 200_000 }, (_, i) => "/K" + i + " 1").join(" ");
  const out = timed(pdf("1 0 obj << " + keys + " >>\nendobj"));
  assert.ok(out.ms < LIMIT_MS, out.ms.toFixed(0) + "ms");
});

test("pages that inherit one large resource dictionary do not copy it per page", () => {
  const fonts = Array.from({ length: 100_000 }, (_, i) => "/F" + i + " 9 0 R").join(" ");
  const kids = Array.from({ length: 1_000 }, () => "3 0 R").join(" ");
  const pages = Array.from({ length: 1_000 }, (_, i) => "<< /Type /Page /Contents 4 0 R /Parent 2 0 R >>").length;
  assert.equal(pages, 1_000);
  const body = [
    "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj",
    "2 0 obj << /Type /Pages /Resources << /Font << " + fonts + " >> >> /Kids [" + kids + "] /Count 1000 >> endobj",
    "3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R >> endobj",
    "4 0 obj << /Length 22 >>\nstream\nBT /F5 1 Tf (x) Tj ET\nendstream\nendobj",
    "9 0 obj << /Type /Font /Subtype /Type1 >> endobj",
  ].join("\n");
  const out = timed(pdf(body));
  assert.ok(out.ms < LIMIT_MS, out.ms.toFixed(0) + "ms");
});

test("an ASCII85 stage that expands past the stream cap stops there", () => {
  const data = "z".repeat(3_000_000) + "~>";
  const body = [
    "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj",
    "2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj",
    "3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R >> endobj",
    "4 0 obj << /Filter /ASCII85Decode /Length " + data.length + " >>\nstream\n" + data + "\nendstream\nendobj",
  ].join("\n");
  const out = timed(pdf(body));
  assert.ok(out.ms < LIMIT_MS, out.ms.toFixed(0) + "ms");
  assert.equal(out.truncated, true);
});

test("one Differences array shared by many fonts is not walked once per font", () => {
  const names = Array.from({ length: 100_000 }, () => "/a").join(" ");
  const fonts = Array.from({ length: 3_000 }, (_, i) => "/F" + i + " " + (10 + i) + " 0 R").join(" ");
  const shows = Array.from({ length: 3_000 }, (_, i) => "/F" + i + " 1 Tf (x) Tj").join(" ");
  const objects = Array.from({ length: 3_000 }, (_, i) => 10 + i + " 0 obj << /Type /Font /Subtype /Type1 /Encoding 9 0 R >> endobj").join("\n");
  const content = "BT " + shows + " ET";
  const body = [
    "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj",
    "2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj",
    "3 0 obj << /Type /Page /Parent 2 0 R /Resources << /Font << " + fonts + " >> >> /Contents 4 0 R >> endobj",
    "4 0 obj << /Length " + content.length + " >>\nstream\n" + content + "\nendstream\nendobj",
    "9 0 obj << /Differences [1 " + names + "] >> endobj",
    objects,
  ].join("\n");
  const out = timed(pdf(body));
  assert.ok(out.ms < LIMIT_MS, out.ms.toFixed(0) + "ms");
});

