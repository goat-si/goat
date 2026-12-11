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
import { extractPdfText, scanPdfText } from "./PdfText.ts";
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
function viewerSnapshot(url: string, stubText: string): DomSnapshot {
  const nodes: Node[] = [
    { type: 9, parent: -1 },
    { type: 1, name: "HTML", parent: 0 },
    { type: 1, name: "BODY", parent: 1 },
    { type: 1, name: "EMBED", parent: 2, attrs: { type: "application/pdf", src: "about:blank" } },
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

function pdfTab(pdfUrl: string, served: { contentType: string; body: Buffer; stub?: string }) {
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
        snapshot: viewerSnapshot(pdfUrl, served.stub ?? "---"),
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
  const scanned = scanPdfText(fixture("chrome-report.pdf"));
  assert.match(scanned, /Revenue grew 12% to \$4\.2 million/);
  const orphan = Buffer.from("%PDF-1.4\n1 0 obj << /Type /Page >> endobj\n2 0 obj << /Length 31 >>\nstream\nBT (Token Bearer abc.def.ghi) Tj ET\nendstream\nendobj\n%%EOF", "latin1");
  assert.match(scanPdfText(orphan), /Token Bearer abc\.def\.ghi/);
});

