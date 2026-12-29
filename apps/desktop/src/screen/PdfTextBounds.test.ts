// Review round 5: every structure of a hostile PDF is read in bounded time and memory (4 MiB inputs), in the
// TypeScript copy; crates/goat2-host-screen/src/direct_cdp/pdf_text_bounds_tests.rs checks the Rust copy alike.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { measureCpu } from "../test-fixtures/cpuTime.ts";
import { extractPdfText } from "./PdfText.ts";
import { Budget, PdfDoc, type PdfValue } from "./PdfTextParse.ts";

const LIMIT_MS = 3_000;

function timed(pdf: Buffer): { readonly ms: number; readonly truncated: boolean } {
  const { result, cpuMs } = measureCpu(() => extractPdfText(pdf));
  return { ms: cpuMs, truncated: result.truncated };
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


// Review round 6: shared page-tree arrays, content arrays and filter arrays are work per visit, and parsing keeps a
// bounded number of values however often one region is re-parsed.

test("a /Kids array shared by many page-tree nodes is not walked once per node", () => {
  const nodes = Array.from({ length: 1_000 }, (_, i) => 10 + i + " 0 obj << /Type /Pages /Kids 5 0 R >> endobj").join("\n");
  const refs = Array.from({ length: 1_000 }, (_, i) => 10 + i + " 0 R").join(" ");
  const body = [
    "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj",
    "2 0 obj << /Type /Pages /Kids [" + refs + "] >> endobj",
    "5 0 obj [" + "6 0 R ".repeat(600_000) + "] endobj",
    nodes,
  ].join("\n");
  const out = timed(pdf(body));
  assert.ok(out.ms < LIMIT_MS, out.ms.toFixed(0) + "ms");
  assert.equal(out.truncated, true);
});

test("pages that share one large /Contents array of references leading nowhere stop at the work budget", () => {
  const pages = Array.from({ length: 1_000 }, (_, i) => 10 + i + " 0 obj << /Type /Page /Contents 5 0 R >> endobj").join("\n");
  const refs = Array.from({ length: 1_000 }, (_, i) => 10 + i + " 0 R").join(" ");
  const body = [
    "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj",
    "2 0 obj << /Type /Pages /Kids [" + refs + "] >> endobj",
    "5 0 obj [" + "9 0 R ".repeat(100_000) + "] endobj",
    // Each reference follows a chain of 16 references that ends in a number, not a stream.
    Array.from({ length: 16 }, (_, i) => (i === 0 ? 9 : 2000 + i) + " 0 obj " + (i === 15 ? "1" : 2001 + i + " 0 R") + " endobj").join("\n"),
    pages,
  ].join("\n");
  const out = timed(pdf(body));
  assert.ok(out.ms < LIMIT_MS, out.ms.toFixed(0) + "ms");
  assert.equal(out.truncated, true);
});

test("an empty stream with a large shared /Filter array is not re-filtered per reference", () => {
  const body = [
    "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj",
    "2 0 obj << /Type /Pages /Kids [3 0 R] >> endobj",
    "3 0 obj << /Type /Page /Contents 5 0 R >> endobj",
    "5 0 obj [" + "6 0 R ".repeat(2_000) + "] endobj",
    "6 0 obj << /Filter 7 0 R /Length 0 >>\nstream\n\nendstream\nendobj",
    "7 0 obj [" + "/AHx ".repeat(100_000) + "] endobj",
  ].join("\n");
  const out = timed(pdf(body));
  assert.ok(out.ms < LIMIT_MS, out.ms.toFixed(0) + "ms");
  assert.equal(out.truncated, true);
});

/** Values the loaded document holds, nested ones included. */
function retainedValues(bytes: Uint8Array): number {
  const doc = new PdfDoc(bytes, new Budget());
  doc.load();
  const stack: PdfValue[] = [...doc.objects.values()].map((o) => o.value);
  let count = 0;
  while (stack.length > 0) {
    const v = stack.pop() as PdfValue;
    count += 1;
    if (Array.isArray(v)) for (const item of v) stack.push(item);
    else if (v instanceof Map) for (const item of v.values()) stack.push(item);
  }
  return count;
}

test("object-stream offsets into whitespace before one large array keep at most a million parsed values", () => {
  const head = Array.from({ length: 200 }, (_, i) => 100 + i + " " + i).join(" ") + "\n";
  const data = head + " ".repeat(200) + "[" + "1 ".repeat(1_800_000) + "]";
  const bytes = pdf("7 0 obj\n<< /Type /ObjStm /N 200 /First " + head.length + " /Length " + data.length + " >>\nstream\n" + data + "\nendstream\nendobj");
  const count = retainedValues(bytes);
  // A million values is the per-document parse budget: about 64 MiB in the Rust copy, less here.
  assert.ok(count <= 1_000_000, String(count));
});

test("one /W array of empty width lists shared by many composite fonts is not walked once per font", () => {
  const fonts = Array.from({ length: 2_000 }, (_, i) => "/F" + i + " " + (10 + i) + " 0 R").join(" ");
  const shows = Array.from({ length: 2_000 }, (_, i) => "/F" + i + " 1 Tf <0001> Tj").join(" ");
  const objects = Array.from({ length: 2_000 }, (_, i) => 10 + i + " 0 obj << /Type /Font /Subtype /Type0 /Encoding /Identity-H /DescendantFonts [8 0 R] >> endobj").join("\n");
  const content = "BT " + shows + " ET";
  const body = [
    "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj",
    "2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj",
    "3 0 obj << /Type /Page /Parent 2 0 R /Resources << /Font << " + fonts + " >> >> /Contents 4 0 R >> endobj",
    "4 0 obj << /Length " + content.length + " >>\nstream\n" + content + "\nendstream\nendobj",
    "8 0 obj << /Type /Font /Subtype /CIDFontType2 /W 9 0 R >> endobj",
    "9 0 obj [" + "0 [] ".repeat(450_000) + "] endobj",
    objects,
  ].join("\n");
  const out = timed(pdf(body));
  assert.ok(out.ms < LIMIT_MS, out.ms.toFixed(0) + "ms");
});
