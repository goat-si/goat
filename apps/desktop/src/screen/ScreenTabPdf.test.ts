// Red-first: PDFs read as text. tab.fetch() of a PDF answers its text (never the raw file bytes), tab.read() of a PDF
// tab answers the document's text even when the viewer shows only stub chrome, and documents without readable text
// (encrypted, scanned) answer a clear note. Fixtures: crates/goat2-host-screen/src/direct_cdp/testdata/pdf.
import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { createTabStore } from "../preview/TabLife.ts";
import { makeTestPort } from "../test-fixtures/previewTestkit.ts";
import type { AgentTabRef } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { readyCdpStub } from "../preview/automation/testing/automationPorts.test.harness.ts";
import { createAutomationDomHelpers } from "../preview/automation/AutomationDomHelpers.ts";
import type { DomSnapshot } from "../preview/automation/ObservationDraftBuilder.ts";
import { isLikelyPdfUrl } from "./InlinePdfRead.ts";
import { extractPdfText, PDF_TEXT_LIMITS, scanPdfText } from "./PdfText.ts";
import { serveRequest } from "./ScreenRelay.ts";

/** A PDF's readable text, or null when it gives none (the contract the inline PDF read kept before PdfText.ts). */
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

type Node = { type: 1 | 3 | 9; name?: string; parent: number; attrs?: Record<string, string>; text?: string };

/** A one-document DOM snapshot: the PDF viewer page Chromium shows (an embed plus whatever stub text it paints). */
function viewerSnapshot(url: string, stubText: string, hostTag = "EMBED"): DomSnapshot {
  const nodes: Node[] = [
    { type: 9, parent: -1 },
    { type: 1, name: "HTML", parent: 0 },
    { type: 1, name: "BODY", parent: 1 },
    { type: 1, name: hostTag, parent: 2, attrs: { type: "application/pdf", src: "about:blank" } },
    { type: 1, name: "DIV", parent: 2 },
    { type: 3, parent: 4, text: stubText },
  ];
  const strings: string[] = [];
  const s = (value: string) => {
    const at = strings.indexOf(value);
    if (at >= 0) return at;
    strings.push(value);
    return strings.length - 1;
  };
  const layout = { nodeIndex: [] as number[], styles: [] as number[][], bounds: [] as number[][], text: [] as number[] };
  nodes.forEach((node, at) => {
    if (node.type === 1 || node.type === 3) {
      layout.nodeIndex.push(at);
      layout.styles.push([s("visible"), s("none"), s("read-only")]);
      layout.bounds.push([10, at * 20, 120, 18]);
      layout.text.push(node.type === 3 ? s(node.text ?? "") : -1);
    }
  });
  return {
    strings,
    documents: [
      {
        documentURL: s(url),
        frameId: s("F_PDF"),
        nodes: {
          parentIndex: nodes.map((n) => n.parent),
          nodeType: nodes.map((n) => n.type),
          nodeName: nodes.map((n) => s(n.name ?? (n.type === 3 ? "#text" : "#document"))),
          backendNodeId: nodes.map((_, i) => i + 1),
          attributes: nodes.map((n) => Object.entries(n.attrs ?? {}).flatMap(([k, v]) => [s(k), s(v)])),
          inputValue: { index: [], value: [] },
          contentDocumentIndex: { index: [], value: [] },
        },
        layout,
      },
    ],
  } as unknown as DomSnapshot;
}

function pdfTab(pdfUrl: string, served: { contentType: string; body: Buffer; stub?: string; hostTag?: string }) {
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
      observeSources: async () => ({
        snapshot: viewerSnapshot(pdfUrl, served.stub ?? "---", served.hostTag),
        ax: [],
        frameTree: { frame: { id: "F_PDF", url: pdfUrl } },
        title: "report.pdf",
        cookies: [],
      }),
      // The page's fetch hands PDF bytes over one byte per character (latin1), as the in-page fetch does.
      fetchInTab: async (_tabId, url) => ({
        kind: "ok" as const, url, status: 200, ok: true, contentType: served.contentType, text: served.body.toString("latin1"),
        byteLength: served.body.length, truncated: false,
      }),
      cdp: async () => readyCdpStub(),
    },
  });
  return { port: ports.portFor(THREAD), destroy: () => ports.destroy() };
}

test("a Chrome-printed PDF (Identity-H fonts with ToUnicode maps) reads as its text", () => {
  assert.equal(extractInlinePdfText(fixture("chrome-report.pdf")), CHROME_REPORT_TEXT);
});

test("object streams, inherited resources, Differences, kerning, inline images and forms read in order", () => {
  assert.equal(extractInlinePdfText(fixture("structured.pdf")), STRUCTURED_TEXT);
});

test("tab.fetch() of a PDF answers its text, never the raw file bytes", async () => {
  const url = "https://docs.example.test/report.pdf";
  const { port, destroy } = pdfTab(url, { contentType: "application/pdf", body: fixture("chrome-report.pdf") });
  const tabRef = (await port.openAgentTab({ requestId: reqId(1), url })) as AgentTabRef;
  const fetched = await serveRequest(port, reqId(2), { op: "fetch", tabRef, url, format: "text", maxChars: 100_000 }, 60_000, () => 0);
  assert.equal(fetched.kind, "ok");
  const value = fetched.value as { text: string; pdf?: { status: string; pages: number } };
  assert.ok(!value.text.includes("%PDF-") && !value.text.includes("FlateDecode"), value.text.slice(0, 120));
  assert.equal(value.text, CHROME_REPORT_TEXT);
  assert.deepEqual(value.pdf, { status: "text", pages: 2 });
  destroy();
});

test("tab.fetch() recognises a PDF by its bytes when the server labels it as a download", async () => {
  const url = "https://docs.example.test/download?id=7";
  const { port, destroy } = pdfTab(url, { contentType: "application/octet-stream", body: fixture("structured.pdf") });
  const tabRef = (await port.openAgentTab({ requestId: reqId(3), url })) as AgentTabRef;
  const fetched = await serveRequest(port, reqId(4), { op: "fetch", tabRef, url, format: "text" }, 60_000, () => 0);
  assert.equal(fetched.kind, "ok");
  assert.equal((fetched.value as { text: string }).text, STRUCTURED_TEXT);
  destroy();
});

test("tab.fetch() of an encrypted or scanned PDF answers no bytes and a note saying why", async () => {
  for (const [name, status] of [["encrypted.pdf", "encrypted"], ["scanned.pdf", "no_text"]] as const) {
    const url = "https://docs.example.test/" + name;
    const { port, destroy } = pdfTab(url, { contentType: "application/pdf", body: fixture(name) });
    const tabRef = (await port.openAgentTab({ requestId: reqId(5), url })) as AgentTabRef;
    const fetched = await serveRequest(port, reqId(6), { op: "fetch", tabRef, url, format: "text" }, 60_000, () => 0);
    assert.equal(fetched.kind, "ok");
    const value = fetched.value as { text: string; pdf?: { status: string; note?: string } };
    assert.equal(value.text, "", name);
    assert.equal(value.pdf?.status, status, name);
    assert.match(value.pdf?.note ?? "", /screenshot/, name);
    destroy();
  }
});

test("tab.read() of a PDF tab answers the document's text even when the viewer shows only stub chrome", async () => {
  const url = "https://docs.example.test/view?doc=q3";
  const { port, destroy } = pdfTab(url, { contentType: "application/pdf", body: fixture("chrome-report.pdf"), stub: "---" });
  const tabRef = (await port.openAgentTab({ requestId: reqId(7), url })) as AgentTabRef;
  const read = await serveRequest(port, reqId(8), { op: "read_page", tabRef, format: "text" }, 60_000, () => 0);
  assert.equal(read.kind, "ok");
  const value = read.value as { text: string; contentType?: string };
  assert.equal(value.contentType, "application/pdf");
  assert.equal(value.text, CHROME_REPORT_TEXT);
  destroy();
});

test("tab.read() reads a PDF behind a /pdf/<id> address when nothing on the page says it is one", async () => {
  assert.equal(isLikelyPdfUrl("https://papers.example.test/pdf/2401.01234v2"), true);
  assert.equal(isLikelyPdfUrl("https://papers.example.test/pdf/2401.01234v2/?download=1#page=2"), true);
  assert.equal(isLikelyPdfUrl("https://docs.example.test/q3.PDF?x=1"), true);
  assert.equal(isLikelyPdfUrl("https://docs.example.test/pdf/"), false);
  assert.equal(isLikelyPdfUrl("https://docs.example.test/pdf/tools/merge"), false);
  assert.equal(isLikelyPdfUrl("https://docs.example.test/?file=/pdf/1"), false);
  const url = "https://papers.example.test/pdf/2401.01234v2";
  const { port, destroy } = pdfTab(url, { contentType: "application/pdf", body: fixture("chrome-report.pdf"), stub: "---", hostTag: "DIV" });
  const tabRef = (await port.openAgentTab({ requestId: reqId(40), url })) as AgentTabRef;
  const read = await serveRequest(port, reqId(41), { op: "read_page", tabRef, format: "text" }, 60_000, () => 0);
  assert.equal(read.kind, "ok");
  assert.equal((read.value as { text: string }).text, CHROME_REPORT_TEXT);
  destroy();
});


// The fetch runs in the page: run its expression against a fetch that answers these bytes.
test("the page's fetch hands a PDF over byte for byte, past the text cap, when the server labels it as a download", async () => {
  const pdf = Buffer.concat([fixture("chrome-report.pdf"), Buffer.alloc(300_000, 0x20)]);
  const helpers = createAutomationDomHelpers(async () => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method: string, params?: Record<string, unknown>) => {
      if (method !== "Runtime.evaluate") return {};
      const pageFetch = async () => new Response(pdf, { headers: { "content-type": "application/octet-stream" } });
      const run = new Function("window", "fetch", "return " + String(params?.["expression"]));
      return { result: { value: await run({ location: { href: "https://docs.example.test/" } }, pageFetch) } };
    },
  }));
  const fetched = await helpers.fetchInTab("tab-1", "https://docs.example.test/download?id=7", { format: "text", timeoutMs: 5_000 });
  assert.ok(fetched !== null && typeof fetched === "object" && fetched.kind === "ok", JSON.stringify(fetched).slice(0, 200));
  assert.equal(fetched.truncated, false);
  assert.ok(Buffer.from(fetched.text, "latin1").equals(pdf), "the PDF bytes arrive intact");
});


test("tab.read() of a page that only embeds a PDF keeps the page's own text", async () => {
  const url = "https://docs.example.test/portal";
  const { port, destroy } = pdfTab(url, { contentType: "text/html; charset=utf-8", body: Buffer.from("<html><body>Welcome to the docs portal</body></html>"), stub: "Welcome to the docs portal" });
  const tabRef = (await port.openAgentTab({ requestId: reqId(9), url })) as AgentTabRef;
  const read = await serveRequest(port, reqId(10), { op: "read_page", tabRef, format: "text" }, 60_000, () => 0);
  assert.equal(read.kind, "ok");
  const value = read.value as { text: string; contentType?: string };
  assert.equal(value.contentType, undefined);
  assert.match(value.text, /Welcome to the docs portal/);
  destroy();
});


test("the tab.pdf() secret scan reads Chrome-printed (CID) text and streams no page uses", () => {
  const scanned = scanPdfText(fixture("chrome-report.pdf")).text;
  assert.match(scanned, /Revenue grew 12% to \$4\.2 million/);
  const orphan = Buffer.from("%PDF-1.4\n1 0 obj << /Type /Page >> endobj\n2 0 obj << /Length 31 >>\nstream\nBT (Token Bearer abc.def.ghi) Tj ET\nendstream\nendobj\n%%EOF", "latin1");
  assert.match(scanPdfText(orphan).text, /Token Bearer abc\.def\.ghi/);
});


// ---- Review round 1: bounded work on hostile PDFs, split magic bytes, refusals that must pass through ----

function pdfWith(objects: Array<[number, string | Buffer]>, root = 1): Buffer {
  const parts: Buffer[] = [Buffer.from("%PDF-1.4\n", "latin1")];
  for (const [num, body] of objects) parts.push(Buffer.from(num + " 0 obj\n", "latin1"), typeof body === "string" ? Buffer.from(body, "latin1") : body, Buffer.from("\nendobj\n", "latin1"));
  parts.push(Buffer.from("trailer\n<< /Root " + root + " 0 R >>\n%%EOF\n", "latin1"));
  return Buffer.concat(parts);
}

test("a content array that repeats one large stream stops at the decoded-bytes budget", () => {
  // A 1 MB comment: no text and no operators, so only the decoded-bytes budget can stop 200 reads of it.
  const big = "%" + "x".repeat(1_000_000);
  const refs = Array.from({ length: 200 }, () => "5 0 R").join(" ");
  const pdf = pdfWith([
    [1, "<< /Type /Catalog /Pages 2 0 R >>"],
    [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
    [3, "<< /Type /Page /Parent 2 0 R /Contents [" + refs + "] >>"],
    [5, "<< /Length " + big.length + " >>\nstream\n" + big + "\nendstream"],
  ]);
  const started = performance.now();
  const result = extractPdfText(pdf);
  assert.ok(performance.now() - started < 2_000, "bounded time");
  assert.equal(result.truncated, true);
});

test("ToUnicode ranges that overwrite the same codes stop at the mapping budget", () => {
  const ranges = Array.from({ length: 1_000 }, () => "<0000> <FFFF> <0041>").join("\n");
  const cmap = "begincmap\n1 begincodespacerange <0000> <FFFF> endcodespacerange\n1000 beginbfrange\n" + ranges + "\nendbfrange\nendcmap";
  const pdf = pdfWith([
    [1, "<< /Type /Catalog /Pages 2 0 R >>"],
    [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
    [3, "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>"],
    [4, "<< /Type /Font /Subtype /Type0 /Encoding /Identity-H /ToUnicode 5 0 R >>"],
    [5, "<< /Length " + cmap.length + " >>\nstream\n" + cmap + "\nendstream"],
    [6, "<< /Length 30 >>\nstream\nBT /F1 12 Tf <0001> Tj ET\nendstream"],
  ]);
  const started = performance.now();
  const result = extractPdfText(pdf);
  assert.ok(performance.now() - started < 2_000, "bounded time: " + (performance.now() - started).toFixed(0) + "ms");
  assert.equal(result.truncated, true);
});

/** A body whose "%PDF-" arrives split across two reads, served as a download. */
function splitPdfResponse(pdf: Buffer): Response {
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(new Uint8Array(pdf.subarray(0, 3)));
      controller.enqueue(new Uint8Array(pdf.subarray(3)));
      controller.close();
    },
  });
  return new Response(body, { headers: { "content-type": "application/octet-stream" } });
}

test("the desktop page fetch recognises a PDF whose magic bytes are split across reads", async () => {
  const pdf = fixture("structured.pdf");
  const helpers = createAutomationDomHelpers(async () => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method: string, params?: Record<string, unknown>) => {
      if (method !== "Runtime.evaluate") return {};
      const run = new Function("window", "fetch", "return " + String(params?.["expression"]));
      return { result: { value: await run({ location: { href: "https://docs.example.test/" } }, async () => splitPdfResponse(pdf)) } };
    },
  }));
  const fetched = await helpers.fetchInTab("tab-1", "https://docs.example.test/download?id=8", { format: "text", timeoutMs: 5_000 });
  assert.ok(fetched !== null && typeof fetched === "object" && fetched.kind === "ok");
  assert.ok(Buffer.from(fetched.text, "latin1").equals(pdf), "the PDF bytes arrive intact");
});

test("the direct backend's page fetch recognises a PDF whose magic bytes are split across reads", async () => {
  const source = readFileSync(new URL("../../../../crates/goat2-host-screen/src/direct_cdp/js/tab_fetch.js", import.meta.url), "utf8").trim().replace(/;$/, "");
  const pdf = fixture("structured.pdf");
  const run = new Function("location", "fetch", "return (" + source + ")(\"https://docs.example.test/download?id=9\", 262144, 5000, \"text\", 4194304);");
  const answer = (await run({ href: "https://docs.example.test/" }, async () => splitPdfResponse(pdf))) as { bodyBase64?: string; text: string };
  assert.ok(typeof answer.bodyBase64 === "string", "handed over as base64, not as text: " + JSON.stringify(answer).slice(0, 120));
  assert.ok(Buffer.from(answer.bodyBase64, "base64").equals(pdf));
});

test("tab.read() of a PDF tab refuses when the PDF fetch's masking lost its history", async () => {
  const { serveReadPageOp } = await import("./ScreenTabExtras.ts");
  const tabRef = { threadId: THREAD, tabId: "t1", generation: 1 } as AgentTabRef;
  const port = {
    observe: async () => ({ url: "https://docs.example.test/r.pdf", title: "r.pdf", contentType: "application/pdf", surfaceGeneration: 1, truncated: false, omitted: { cap: 0, sensitive: 0 }, elements: [], frames: [] }),
    fetchInTab: async () => ({ kind: "refused", reason: "redaction_history_lost", message: "lost" }),
  } as unknown as Parameters<typeof serveReadPageOp>[0]["port"];
  const out = await serveReadPageOp({ port, id: reqId(30), tabRef, request: { format: "text" }, deadline: 60_000, now: () => 0, maxReplyBytes: 1_000_000 });
  assert.deepEqual(out, { kind: "refused", reason: "redaction_history_lost" });
});

test("the tab.pdf() secret scan is incomplete when a content stream cannot be decoded", () => {
  const pdf = pdfWith([
    [1, "<< /Type /Catalog /Pages 2 0 R >>"],
    [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
    [3, "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>"],
    [4, "<< /Filter /LZWDecode /Length 8 >>\nstream\n\x80\x0b\x60\x50\x22\x0c\x0c\x85\nendstream"],
  ]);
  assert.equal(scanPdfText(pdf).complete, false);
  assert.equal(scanPdfText(fixture("chrome-report.pdf")).complete, true);
});


// ---- Review round 2: per-glyph work, raw re-reads, and a print scan that never passes what it did not read ----

function cmapPdf(rangeCount: number, shownBytes: number): Buffer {
  const spaces = Array.from({ length: rangeCount }, (_, i) => "<" + (0x10000000 + i * 2).toString(16).toUpperCase() + "> <" + (0x10000000 + i * 2).toString(16).toUpperCase() + ">").join("\n");
  const cmap = "begincmap\n" + rangeCount + " begincodespacerange\n" + spaces + "\nendcodespacerange\n1 beginbfchar <0041> <0041> endbfchar\nendcmap";
  const content = "BT /F1 12 Tf <" + "00".repeat(shownBytes) + "> Tj ET";
  return pdfWith([
    [1, "<< /Type /Catalog /Pages 2 0 R >>"],
    [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
    [3, "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>"],
    [4, "<< /Type /Font /Subtype /Type0 /Encoding /Identity-H /ToUnicode 5 0 R >>"],
    [5, "<< /Length " + cmap.length + " >>\nstream\n" + cmap + "\nendstream"],
    [6, "<< /Length " + content.length + " >>\nstream\n" + content + "\nendstream"],
  ]);
}

test("many codespace ranges and a long shown string stay within bounded work", () => {
  const started = performance.now();
  extractPdfText(cmapPdf(50_000, 400_000));
  assert.ok(performance.now() - started < 2_000, "bounded time: " + (performance.now() - started).toFixed(0) + "ms");
});

test("a large raw stream referenced many times stops at the budget without re-reading it", () => {
  const raw = "%" + "x".repeat(2_000_000);
  const refs = Array.from({ length: 300_000 }, () => "5 0 R").join(" ");
  const pdf = pdfWith([
    [1, "<< /Type /Catalog /Pages 2 0 R >>"],
    [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
    [3, "<< /Type /Page /Parent 2 0 R /Contents [" + refs + "] >>"],
    [5, "<< /Length " + raw.length + " >>\nstream\n" + raw + "\nendstream"],
  ]);
  const started = performance.now();
  const result = extractPdfText(pdf);
  assert.ok(performance.now() - started < 2_000, "bounded time");
  assert.equal(result.truncated, true);
});

test("the print scan is incomplete when content, forms, glyphs or objects could not be read", () => {
  const page = (contents: string, extra: Array<[number, string]> = [], resources = "") =>
    pdfWith([
      [1, "<< /Type /Catalog /Pages 2 0 R >>"],
      [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
      [3, "<< /Type /Page /Parent 2 0 R " + resources + " /Contents 4 0 R >>"],
      [4, "<< /Length " + contents.length + " >>\nstream\n" + contents + "\nendstream"],
      ...extra,
    ]);
  // Content that stops parsing before its text.
  assert.equal(scanPdfText(page("] BT (Token) Tj ET")).complete, false, "aborted content");
  // Text five forms deep, past the form-depth cap.
  const forms: Array<[number, string]> = [];
  for (let i = 0; i < 6; i += 1) {
    const body = i < 5 ? "/X" + (i + 1) + " Do" : "BT (Deep secret) Tj ET";
    forms.push([10 + i, "<< /Type /XObject /Subtype /Form /Resources << /XObject << /X" + (i + 1) + " " + (11 + i) + " 0 R >> >> /Length " + body.length + " >>\nstream\n" + body + "\nendstream"]);
  }
  assert.equal(scanPdfText(page("/X0 Do", forms, "/Resources << /XObject << /X0 10 0 R >> >>")).complete, false, "form depth");
  // Glyphs of a composite font without a Unicode map.
  assert.equal(scanPdfText(page("BT /F1 12 Tf <00410042> Tj ET", [[5, "<< /Type /Font /Subtype /Type0 /Encoding /Identity-H >>"]], "/Resources << /Font << /F1 5 0 R >> >>")).complete, false, "unmapped glyphs");
  // An object that does not parse.
  assert.equal(scanPdfText(page("BT (Fine) Tj ET", [[7, "<< /Length 4 /Broken [ >>"]])).complete, false, "unparsed object");
  // A clean print is complete.
  assert.equal(scanPdfText(page("BT (Fine) Tj ET")).complete, true);
});


// ---- Review round 3: CMap output size and decoded output are bounded before they are built ----

function mappedPdf(cmap: string, content: Buffer): Buffer {
  return pdfWith([
    [1, "<< /Type /Catalog /Pages 2 0 R >>"],
    [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
    [3, "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>"],
    [4, "<< /Type /Font /Subtype /Type0 /Encoding /Identity-H /ToUnicode 5 0 R >>"],
    [5, "<< /Length " + cmap.length + " >>\nstream\n" + cmap + "\nendstream"],
    [6, Buffer.concat([Buffer.from("<< /Length " + content.length + " >>\nstream\n", "latin1"), content, Buffer.from("\nendstream", "latin1")])],
  ]);
}

test("a CMap range whose destination is very long is not expanded into every code", () => {
  const dst = "0041".repeat(4_000);
  const cmap = "begincmap\n1 begincodespacerange <0000> <FFFF> endcodespacerange\n1 beginbfrange\n<0000> <FFFF> <" + dst + ">\nendbfrange\nendcmap";
  const started = performance.now();
  const result = extractPdfText(mappedPdf(cmap, Buffer.from("BT /F1 12 Tf <0001> Tj ET", "latin1")));
  assert.ok(performance.now() - started < 2_000, "bounded time: " + (performance.now() - started).toFixed(0) + "ms");
  assert.equal(result.truncated, true);
});

test("a mapped string shown many times stops at the output cap while it is decoded", () => {
  const dst = "0041".repeat(250);
  const cmap = "begincmap\n1 begincodespacerange <0000> <FFFF> endcodespacerange\n1 beginbfchar\n<0001> <" + dst + ">\nendbfchar\nendcmap";
  const codes = Buffer.alloc(3_000_000);
  for (let i = 1; i < codes.length; i += 2) codes[i] = 1;
  const content = Buffer.concat([Buffer.from("BT /F1 12 Tf (", "latin1"), codes, Buffer.from(") Tj ET", "latin1")]);
  const started = performance.now();
  const result = extractPdfText(mappedPdf(cmap, content));
  assert.ok(performance.now() - started < 2_000, "bounded time: " + (performance.now() - started).toFixed(0) + "ms");
  assert.equal(result.truncated, true);
  assert.ok(result.text.length <= PDF_TEXT_LIMITS.maxTextChars);
});


// ---- Review round 4: width ranges with absurd CIDs, and glyph names that expand to many units ----

test("a CID width range with an absurd CID finishes", () => {
  const pdf = pdfWith([
    [1, "<< /Type /Catalog /Pages 2 0 R >>"],
    [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
    [3, "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>"],
    [4, "<< /Type /Font /Subtype /Type0 /Encoding /Identity-H /DescendantFonts [5 0 R] >>"],
    [5, "<< /Type /Font /Subtype /CIDFontType2 /W [100000000000000000000 100000000000000000000 500] >>"],
    [6, "<< /Length 25 >>\nstream\nBT /F1 12 Tf <0001> Tj ET\nendstream"],
  ]);
  const started = performance.now();
  extractPdfText(pdf);
  assert.ok(performance.now() - started < 2_000);
});

test("a simple font whose glyph names expand to many units stops at the output cap", () => {
  const name = "uni" + "0041".repeat(63);
  const shown = Buffer.alloc(3_000_000, 1);
  const content = Buffer.concat([Buffer.from("BT /F1 12 Tf (", "latin1"), shown, Buffer.from(") Tj ET", "latin1")]);
  const pdf = pdfWith([
    [1, "<< /Type /Catalog /Pages 2 0 R >>"],
    [2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"],
    [3, "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>"],
    [4, "<< /Type /Font /Subtype /Type1 /Encoding << /Differences [1 /" + name + "] >> >>"],
    [6, Buffer.concat([Buffer.from("<< /Length " + content.length + " >>\nstream\n", "latin1"), content, Buffer.from("\nendstream", "latin1")])],
  ]);
  const result = extractPdfText(pdf);
  assert.equal(result.truncated, true);
  assert.ok(result.text.length <= PDF_TEXT_LIMITS.maxTextChars);
});

