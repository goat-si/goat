// PDF golden parsing, wire fetch contract, fail-closed print secret scan, and hostile PDF DoS bounds.
import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { createTabStore } from "../preview/TabLife.ts";
import { measureCpu } from "../test-fixtures/cpuTime.ts";
import { makeTestPort } from "../test-fixtures/previewTestkit.ts";
import type { AgentTabRef } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { readyCdpStub } from "../preview/automation/testing/automationPorts.test.harness.ts";
import type { DomSnapshot } from "../preview/automation/ObservationDraftBuilder.ts";
import { extractPdfText, PDF_TEXT_LIMITS, scanPdfText } from "./PdfText.ts";
import { serveRequest } from "./ScreenRelay.ts";

const extractInlinePdfText = (raw: string | Uint8Array): string | null => {
  const result = extractPdfText(typeof raw === "string" ? Buffer.from(raw, "latin1") : raw);
  return result.status === "text" ? result.text : null;
};

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "local:thread-pdf-read";
const reqId = (n: number) => EPOCH + ".host-pdf:" + n;
const fixture = (name: string) => readFileSync(new URL("../../../../crates/goat2-host-screen/src/direct_cdp/testdata/pdf/" + name, import.meta.url));

const CHROME_REPORT_TEXT =
  "Quarterly Report\nRevenue grew 12% to $4.2 million in the third quarter.\n분기 매출이 증가했습니다.\nPage one ends here.\n\nSecond Page\nOperating costs fell by 3%.";
const STRUCTURED_TEXT = "Invoice #2041\nAmount due: 1,250.00 EUR\nfinal notice \u2192 paid\nSigned by the treasurer\nThe end";

function pdfWith(objects: Array<[number, string | Buffer]>, root = 1): Buffer {
  const parts: Buffer[] = [Buffer.from("%PDF-1.4\n", "latin1")];
  for (const [num, body] of objects) parts.push(Buffer.from(num + " 0 obj\n", "latin1"), typeof body === "string" ? Buffer.from(body, "latin1") : body, Buffer.from("\nendobj\n", "latin1"));
  parts.push(Buffer.from("trailer\n<< /Root " + root + " 0 R >>\n%%EOF\n", "latin1"));
  return Buffer.concat(parts);
}

function pdfTab(pdfUrl: string, served: { contentType: string; body: Buffer }) {
  const store = createTabStore(makeTestPort("darwin").port);
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "pdf-read-tab",
    renderer: {
      open({ threadKey, tabId, url }) {
        const runtimeId = runtimeTabIdFor(threadKey, tabId)!;
        const st = {
          tabId: runtimeId, webContentsId: 701, navStatus: { kind: "Success" as const, url, title: "report.pdf" },
          canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system" as const,
          audioMuted: false, audible: false, controller: "agent" as const, capturing: false, unresponsive: false,
          downloading: false, slowLoading: false, updatedAt: "2026-12-11T00:00:00.000Z",
        };
        store.set(runtimeId, st);
        store.emitIfCurrent(runtimeId, st);
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => store.get().get(id) ?? null,
      subscribe: (listener) => store.subscribe(listener),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => ({ snapshot: { strings: [], documents: [] } as unknown as DomSnapshot, ax: [], frameTree: { frame: { id: "F_PDF", url: pdfUrl } }, title: "report.pdf", cookies: [] }),
      fetchInTab: async (_tabId, url) => ({
        kind: "ok" as const, url, status: 200, ok: true, contentType: served.contentType, text: served.body.toString("latin1"),
        byteLength: served.body.length, truncated: false,
      }),
      cdp: async () => readyCdpStub(),
    },
  });
  return { port: ports.portFor(THREAD), destroy: () => ports.destroy() };
}

test("golden PDF fixtures (Identity-H ToUnicode and object streams/forms/Differences) parse in order", () => {
  assert.equal(extractInlinePdfText(fixture("chrome-report.pdf")), CHROME_REPORT_TEXT);
  assert.equal(extractInlinePdfText(fixture("structured.pdf")), STRUCTURED_TEXT);
});

test("tab.fetch() extracts PDF text (never raw bytes) and classifies encrypted/scanned PDFs", async () => {
  const url = "https://docs.example.test/report.pdf";
  const { port, destroy } = pdfTab(url, { contentType: "application/pdf", body: fixture("chrome-report.pdf") });
  const tabRef = (await port.openAgentTab({ requestId: reqId(1), url })) as AgentTabRef;
  const fetched = await serveRequest(port, reqId(2), { op: "fetch", tabRef, url, format: "text", maxChars: 100_000 }, 60_000, () => 0);
  assert.equal(fetched.kind, "ok");
  const value = fetched.value as { text: string; pdf?: { status: string; pages: number } };
  assert.ok(!value.text.includes("%PDF-"));
  assert.equal(value.text, CHROME_REPORT_TEXT);
  assert.deepEqual(value.pdf, { status: "text", pages: 2 });
  destroy();

  for (const [name, status] of [["encrypted.pdf", "encrypted"], ["scanned.pdf", "no_text"]] as const) {
    const u = "https://docs.example.test/" + name;
    const h = pdfTab(u, { contentType: "application/pdf", body: fixture(name) });
    const ref = (await h.port.openAgentTab({ requestId: reqId(5), url: u })) as AgentTabRef;
    const res = await serveRequest(h.port, reqId(6), { op: "fetch", tabRef: ref, url: u, format: "text" }, 60_000, () => 0);
    assert.equal(res.kind, "ok");
    const v = res.value as { text: string; pdf?: { status: string; note?: string } };
    assert.equal(v.text, "", name);
    assert.equal(v.pdf?.status, status, name);
    h.destroy();
  }
});

test("direct backend page fetch recognises PDF whose magic bytes are split across stream chunks", async () => {
  const source = readFileSync(new URL("../../../../crates/goat2-host-screen/src/direct_cdp/js/tab_fetch.js", import.meta.url), "utf8").trim().replace(/;$/, "");
  const pdf = fixture("structured.pdf");
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(new Uint8Array(pdf.subarray(0, 3)));
      controller.enqueue(new Uint8Array(pdf.subarray(3)));
      controller.close();
    },
  });
  const run = new Function("location", "fetch", "return (" + source + ")(\"https://docs.example.test/download?id=9\", 262144, 5000, \"text\", 4194304);");
  const answer = (await run({ href: "https://docs.example.test/" }, async () => new Response(body, { headers: { "content-type": "application/octet-stream" } }))) as { bodyBase64?: string };
  assert.ok(typeof answer.bodyBase64 === "string");
  assert.ok(Buffer.from(answer.bodyBase64, "base64").equals(pdf));
});

test("tab.read() of a PDF tab refuses when redaction history was lost", async () => {
  const { serveReadPageOp } = await import("./ScreenTabExtras.ts");
  const tabRef = { threadId: THREAD, tabId: "t1", generation: 1 } as AgentTabRef;
  const port = {
    observe: async () => ({ url: "https://docs.example.test/r.pdf", title: "r.pdf", contentType: "application/pdf", surfaceGeneration: 1, truncated: false, omitted: { cap: 0, sensitive: 0 }, elements: [], frames: [] }),
    fetchInTab: async () => ({ kind: "refused", reason: "redaction_history_lost", message: "lost" }),
  } as unknown as Parameters<typeof serveReadPageOp>[0]["port"];
  assert.deepEqual(await serveReadPageOp({ port, id: reqId(30), tabRef, request: { format: "text" }, deadline: 60_000, now: () => 0, maxReplyBytes: 1_000_000 }), { kind: "refused", reason: "redaction_history_lost" });
});

test("tab.pdf() secret scan reads CID text and orphan streams, and marks incomplete on undecodable/deep/unmapped/broken PDFs", () => {
  assert.match(scanPdfText(fixture("chrome-report.pdf")).text, /Revenue grew 12% to \$4\.2 million/);
  assert.equal(scanPdfText(fixture("chrome-report.pdf")).complete, true);
  const orphan = Buffer.from("%PDF-1.4\n1 0 obj << /Type /Page >> endobj\n2 0 obj << /Length 31 >>\nstream\nBT (Token Bearer abc.def.ghi) Tj ET\nendstream\nendobj\n%%EOF", "latin1");
  assert.match(scanPdfText(orphan).text, /Token Bearer abc\.def\.ghi/);

  const page = (contents: string, extra: Array<[number, string]> = [], resources = "") =>
    pdfWith([
      [1, "<< /Type /Catalog /Pages 2 0 R >>"],
      [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
      [3, "<< /Type /Page /Parent 2 0 R " + resources + " /Contents 4 0 R >>"],
      [4, "<< /Length " + contents.length + " >>\nstream\n" + contents + "\nendstream"],
      ...extra,
    ]);
  assert.equal(scanPdfText(pdfWith([[1, "<< /Type /Catalog /Pages 2 0 R >>"], [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"], [3, "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>"], [4, "<< /Filter /LZWDecode /Length 8 >>\nstream\n\x80\x0b\x60\x50\x22\x0c\x0c\x85\nendstream"]])).complete, false);
  assert.equal(scanPdfText(page("] BT (Token) Tj ET")).complete, false, "aborted content");
  const forms: Array<[number, string]> = [];
  for (let i = 0; i < 6; i += 1) {
    const body = i < 5 ? "/X" + (i + 1) + " Do" : "BT (Deep secret) Tj ET";
    forms.push([10 + i, "<< /Type /XObject /Subtype /Form /Resources << /XObject << /X" + (i + 1) + " " + (11 + i) + " 0 R >> >> /Length " + body.length + " >>\nstream\n" + body + "\nendstream"]);
  }
  assert.equal(scanPdfText(page("/X0 Do", forms, "/Resources << /XObject << /X0 10 0 R >> >>")).complete, false, "form depth");
  assert.equal(scanPdfText(page("BT /F1 12 Tf <00410042> Tj ET", [[5, "<< /Type /Font /Subtype /Type0 /Encoding /Identity-H >>"]], "/Resources << /Font << /F1 5 0 R >> >>")).complete, false, "unmapped glyphs");
  assert.equal(scanPdfText(page("BT (Fine) Tj ET", [[7, "<< /Length 4 /Broken [ >>"]])).complete, false, "unparsed object");
  assert.equal(scanPdfText(page("BT (Fine) Tj ET")).complete, true);
});

test("hostile PDFs hit decode, CMap, CID width, and output-expansion budgets in bounded CPU time", () => {
  const big = "%" + "x".repeat(1_000_000);
  const repeated = pdfWith([
    [1, "<< /Type /Catalog /Pages 2 0 R >>"], [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
    [3, "<< /Type /Page /Parent 2 0 R /Contents [" + Array.from({ length: 200 }, () => "5 0 R").join(" ") + "] >>"],
    [5, "<< /Length " + big.length + " >>\nstream\n" + big + "\nendstream"],
  ]);
  const r1 = measureCpu(() => extractPdfText(repeated));
  assert.ok(r1.cpuMs < 2_000 && r1.result.truncated);

  const dst = "0041".repeat(4_000);
  const cmap = "begincmap\n1 begincodespacerange <0000> <FFFF> endcodespacerange\n1 beginbfrange\n<0000> <FFFF> <" + dst + ">\nendbfrange\nendcmap";
  const mapped = pdfWith([
    [1, "<< /Type /Catalog /Pages 2 0 R >>"], [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
    [3, "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>"],
    [4, "<< /Type /Font /Subtype /Type0 /Encoding /Identity-H /ToUnicode 5 0 R >>"],
    [5, "<< /Length " + cmap.length + " >>\nstream\n" + cmap + "\nendstream"],
    [6, "<< /Length 25 >>\nstream\nBT /F1 12 Tf <0001> Tj ET\nendstream"],
  ]);
  const r2 = measureCpu(() => extractPdfText(mapped));
  assert.ok(r2.cpuMs < 2_000 && r2.result.truncated);

  const absurdCid = pdfWith([
    [1, "<< /Type /Catalog /Pages 2 0 R >>"], [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
    [3, "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>"],
    [4, "<< /Type /Font /Subtype /Type0 /Encoding /Identity-H /DescendantFonts [5 0 R] >>"],
    [5, "<< /Type /Font /Subtype /CIDFontType2 /W [100000000000000000000 100000000000000000000 500] >>"],
    [6, "<< /Length 25 >>\nstream\nBT /F1 12 Tf <0001> Tj ET\nendstream"],
  ]);
  assert.ok(measureCpu(() => extractPdfText(absurdCid)).cpuMs < 2_000);

  const name = "uni" + "0041".repeat(63);
  const content = Buffer.concat([Buffer.from("BT /F1 12 Tf (", "latin1"), Buffer.alloc(3_000_000, 1), Buffer.from(") Tj ET", "latin1")]);
  const expand = pdfWith([
    [1, "<< /Type /Catalog /Pages 2 0 R >>"], [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
    [3, "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>"],
    [4, "<< /Type /Font /Subtype /Type1 /Encoding << /Differences [1 /" + name + "] >> >>"],
    [6, Buffer.concat([Buffer.from("<< /Length " + content.length + " >>\nstream\n", "latin1"), content, Buffer.from("\nendstream", "latin1")])],
  ]);
  const r4 = extractPdfText(expand);
  assert.equal(r4.truncated, true);
  assert.ok(r4.text.length <= PDF_TEXT_LIMITS.maxTextChars);
});
