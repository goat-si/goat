// discipline-allow: test-no-duplicate-sibling-file split from oversized monolith test file to stay under line budget
import { strict as assert } from "node:assert";
import { test, type TestContext } from "node:test";
import { body, snapshot } from "./testing/browserSnapshot.test.harness.ts";
import { deflateSync } from "node:zlib";
import { createManagedPopupRegistry } from "../PopupLifecycle.ts";
import { flush } from "../../test-fixtures/previewTestkit.ts";
import { extractPdfText } from "../../screen/PdfText.ts";
import { serveRequest } from "../../screen/ScreenRelay.ts";
import { runtimeTabIdFor, type AgentTabRenderer, type AutomationTabSource } from "./AutomationPorts.ts";
import { rendererTab, loaded } from "./testing/browserTab.test.harness.ts";

const extractInlinePdfText = (raw: string | Uint8Array): string | null => {
  const result = extractPdfText(typeof raw === "string" ? Buffer.from(raw, "latin1") : raw);
  return result.status === "text" ? result.text : null;
};

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "local:thread-hotfix2";
const reqId = (n: number) => `${EPOCH}.host-hotfix2:${n}`;

function browserTab(t: TestContext, ...args: [string, number, string, Partial<AutomationTabSource>, AgentTabRenderer["close"]?]) {
  const { store, ports } = rendererTab(t, EPOCH, ...args);
  const port = ports.portFor(THREAD);
  async function open(n: number, url: string) {
    const ref = await port.openAgentTab({ requestId: reqId(n), url });
    assert.ok(!("kind" in ref));
    return ref;
  }
  async function list() {
    const result = await port.listTabs();
    assert.ok(!("kind" in result));
    return result.tabs;
  }
  return { store, port, open, list };
}

test("BD-210: adopted popup preserves isPopup/openerTabId/adopted metadata in listTabs() & tabStatus(), and listTabs() URL matches observe() URL", async (t) => {
  const registry = createManagedPopupRegistry();
  const popupUrl = "https://postcode.map.daum.net/search?origin=https%3A%2F%2Fshop.example&token=ghp_123456789012345678901234567890123456";
  let popupClosed = false;
  const popupWc = {
    id: 950,
    isDestroyed: () => popupClosed,
    getURL: () => popupUrl,
    getTitle: () => "Daum Postcode",
    navigationHistory: { canGoBack: () => false, canGoForward: () => false },
    close: () => { popupClosed = true; },
    once: () => undefined,
  } as unknown as Electron.WebContents;
  const { store, port, open, list } = browserTab(t, "opener-1", 501, "Checkout", {
    state(id) {
      const stored = store.get().get(id);
      if (stored) return stored;
      const popup = registry.getPopup(id);
      if (!popup || popup.webContents.isDestroyed()) return null;
      return loaded(id, popup.webContents.id, "https://postcode.map.daum.net/search", "Daum Postcode");
    },
    observeSources: async id => id !== "popup-daum-1" ? "unavailable" : ({
      snapshot: snapshot([body("FP0", popupUrl, { type: 3, parent: 1, text: "Search address" })]),
      frameTree: { frame: { id: "FP0", url: popupUrl } }, title: "Daum Postcode", ax: [], cookies: [],
    }),
    listPopups: id => registry.listPopups(id),
    getPopup: id => registry.getPopup(id),
    adoptPopup(id) {
      registry.updatePopup?.(id, { adopted: true });
      return true;
    },
  });
  const openerRef = await open(10, "https://shop.example/checkout");
  registry.registerPopup({
    tabId: "popup-daum-1", openerTabId: openerRef.tabId, openerOrigin: "https://shop.example",
    url: "about:blank", webContents: popupWc, hidden: true, adopted: false, reveal: () => undefined,
    close() {
      popupClosed = true;
      registry.unregisterPopup("popup-daum-1");
    },
  });
  const adopted = await port.selectTab({ tabId: "popup-daum-1" });
  assert.ok(!("kind" in adopted));
  const entry = (await list()).find(tab => tab.tabId === "popup-daum-1");
  assert.ok(entry);
  assert.equal(entry.hidden, true);
  const status = await port.tabStatus(adopted.tabRef);
  assert.ok(!("kind" in status));
  for (const tab of [entry, status]) {
    assert.equal(tab.isPopup, true);
    assert.equal(tab.openerTabId, openerRef.tabId);
    assert.equal(tab.adopted, true);
  }
  const obs = await port.observe(adopted.tabRef);
  assert.ok(!("kind" in obs));
  assert.equal(obs.url, entry.url);
  assert.equal((await port.closeAgentTab(reqId(11), adopted.tabRef)).kind, "dispatched");
  assert.equal((await list()).some(tab => tab.tabId === "popup-daum-1"), false);
});

test("BD-101: closeAgentTab synchronously removes closed tab before resolving so listTabs() has zero 500ms ghost tabs", async (t) => {
  let delayedRendererClose: (() => void) | undefined;
  const { store, port, open, list } = browserTab(t, "ghost-tab", 801, "Ghost Test", {}, ({ threadKey, tabId }) => {
    const id = runtimeTabIdFor(threadKey, tabId)!;
    delayedRendererClose = () => {
      const prev = store.get().get(id);
      const next = new Map(store.get());
      next.delete(id);
      store.replace(next);
      if (prev) store.emit(id, { ...prev, webContentsId: null, navStatus: { kind: "Idle" } });
    };
    return true;
  });
  const events: string[] = [];
  port.subscribe(ev => { if (ev.kind === "state" && ev.reset === "closed") events.push(ev.reset); });
  const tabRef = await open(30, "https://example.com/ghost");
  assert.equal((await list()).length, 1);
  assert.equal((await port.closeAgentTab(reqId(31), tabRef)).kind, "dispatched");
  assert.equal((await list()).length, 0, "closed tab must disappear before renderer IPC");
  const statusAfter = await port.tabStatus(tabRef);
  assert.ok("kind" in statusAfter && statusAfter.reason === "tab_closed");

  // Delayed renderer IPC firing later must be a clean no-op (no double closed event)
  await flush();
  assert.equal(events.length, 1, "exactly one closed event emitted");
  assert.ok(delayedRendererClose);
  delayedRendererClose();
  await flush();
  assert.equal(events.length, 1, "delayed renderer cleanup must not double-emit closed");
});

function compressedStream(text: string) {
  const deflated = deflateSync(Buffer.from(text, "latin1"));
  return Buffer.concat([
    Buffer.from(`%PDF-1.5\n1 0 obj << /Filter /FlateDecode /Length ${deflated.byteLength} >> stream\n`, "latin1"),
    deflated,
    Buffer.from("\nendstream endobj\n%%EOF", "latin1"),
  ]);
}

function pdfTab(t: TestContext, url: string, read: () => string | undefined, cookie?: string) {
  const title = cookie ? "Confidential PDF" : "1706.03762.pdf";
  const attrs = { type: "application/pdf", src: cookie ? url : "about:blank" };
  const frame = cookie
    ? body("F_PDF", url, { type: 1, name: "EMBED", parent: 1, attrs })
    : { url, frameId: "F_PDF", nodes: [
        { type: 9, parent: -1 }, { type: 1, name: "HTML", parent: 0 },
        { type: 1, name: "BODY", parent: 1 }, { type: 1, name: "EMBED", parent: 2, attrs },
      ] } as const;
  return browserTab(t, cookie ? "pdf-sec-tab" : "pdf-tab", cookie ? 901 : 601, title, {
    ...(cookie ? {
      mainFrameLoaderId: async () => "loader-pdf-1",
      mainFrameHistoryEntryId: async () => 1,
      fillSecretField: async () => "ok" as const,
    } : {}),
    observeSources: async () => ({
      snapshot: snapshot([frame]), title, ax: [],
      frameTree: { frame: { id: "F_PDF", url } }, cookies: cookie ? [{ name: "sid", value: cookie }] : [],
    }),
    fetchInTab: async (_id, target) => {
      const text = read();
      if (text === undefined) return "unavailable";
      return {
        kind: "ok", url: target, status: 200, ok: true, contentType: "application/pdf", text,
        truncated: false, ...(cookie ? { byteLength: text.length } : {}),
      };
    },
  });
}

test("BT-K09: inline PDF read() detects Chromium PDF embed / application/pdf and returns non-empty PDF text or structured metadata + tab.fetch() guidance", async (t) => {
  const pdfUrl = "https://arxiv.org/pdf/1706.03762";
  // Simple uncompressed PDF containing readable text stream
  const samplePdf = "%PDF-1.4\n1 0 obj << /Length 44 >> stream\nBT /F1 12 Tf (Attention Is All You Need) Tj ET\nendstream endobj\n%%EOF";
  let payload: string | undefined = samplePdf;
  const { port, open } = pdfTab(t, pdfUrl, () => payload);
  const tabRef = await open(20, pdfUrl);
  async function read(n: number) {
    const result = await serveRequest(port, reqId(n), { op: "read_page", tabRef, format: "markdown" }, 60_000, () => 0);
    assert.equal(result.kind, "ok");
    const value = result.value as { text: string; totalBytes: number; contentType?: string };
    assert.ok(value.totalBytes > 0, "inline PDF should always yield text or guidance");
    return value;
  }
  const extracted = await read(21);
  assert.ok(extracted.text.includes("Attention Is All You Need"));
  assert.equal(extracted.contentType, "application/pdf");

  payload = "%PDF-1.7\n%binary-scanned-only";
  const binary = await read(22);
  assert.match(binary.text, /application\/pdf|PDF/i);
  assert.match(binary.text, /tab\.fetch\(/);
  assert.match(binary.text, /bytes/i);
  payload = undefined;
  assert.match((await read(23)).text, /tab\.fetch\(/);
  const compressed = compressedStream("BT /F1 12 Tf (FlateDecode Korean Map Guide) Tj ET");
  assert.equal(extractInlinePdfText(compressed), "FlateDecode Korean Map Guide");
});

test("P0-2 (Inline PDF redaction & DeliverySession): redacts static + dynamic secrets inside FlateDecode PDF streams and enforces secret fence", async (t) => {
  const pdfUrl = "https://docs.example/confidential.pdf";
  const staticSecret = ["ghp", "123456789012345678901234567890123456"].join("_");
  const dynamicCookieSecret = "session_secret_cookie_value_99887766";
  const hexSecret = ["sk", "live", "123456789012345678901234"].join("_");
  const hexEncoded = Buffer.from(hexSecret, "latin1").toString("hex");
  const rawContentStream = `BT /F1 12 Tf (Quarterly Report token=${staticSecret} cookie=${dynamicCookieSecret}) Tj <${hexEncoded}> Tj ET`;
  const pdf = compressedStream(rawContentStream).toString("latin1");
  let fetchCalls = 0;
  const { port, open } = pdfTab(t, pdfUrl, () => {
    fetchCalls++;
    return pdf;
  }, dynamicCookieSecret);
  const tabRef = await open(1, pdfUrl);
  const readRes = await serveRequest(port, reqId(2), { op: "read_page", tabRef, format: "markdown" }, 60_000, () => 0);
  assert.equal(readRes.kind, "ok");
  const val = readRes.value as { text: string; contentType?: string };
  assert.equal(val.contentType, "application/pdf");
  assert.ok(val.text.includes("Quarterly Report"), `expected non-secret PDF text to remain readable, got: ${val.text}`);
  assert.ok(!val.text.includes(staticSecret), `static secret inside FlateDecode PDF must be redacted, got: ${val.text}`);
  assert.ok(!val.text.includes(dynamicCookieSecret), `dynamic cookie secret inside FlateDecode PDF must be redacted, got: ${val.text}`);
  assert.ok(!val.text.includes(hexSecret), `hex-encoded secret inside FlateDecode PDF must be redacted, got: ${val.text}`);

  // Arm secret fence on the same document via fillSecret -> read_page must fail closed with redaction_refused without fetching PDF
  const field = { origin: "https://docs.example", backendNodeId: 2 };
  const fillRes = await port.fillSecret(reqId(3), tabRef, field, "SuperSecretPassword!999");
  assert.equal(fillRes.kind, "dispatched");
  const callsBeforeFenced = fetchCalls;
  const fencedRead = await serveRequest(port, reqId(4), { op: "read_page", tabRef, format: "markdown" }, 60_000, () => 0);
  assert.equal(fencedRead.kind, "refused", `secret-fenced PDF read_page must refuse fail-closed, got: ${JSON.stringify(fencedRead)}`);
  assert.equal(fencedRead.reason, "redaction_refused");
  assert.equal(fetchCalls, callsBeforeFenced, "secret-fenced read_page must not invoke tabs.fetchInTab");
});

// Warm once and use the median to tolerate one scheduling spike on a busy runner.
const P1_3_CEILING_MS = 500;
function medianParseMs(input: string): number {
  extractInlinePdfText(input);
  const runs: number[] = [];
  for (let i = 0; i < 3; i += 1) {
    const started = performance.now();
    extractInlinePdfText(input);
    runs.push(performance.now() - started);
  }
  return runs.sort((a, b) => a - b)[1]!;
}

test("P1-3 (ReDoS): extractInlinePdfText stays linear on 20,000 repeated unclosed BT tokens and '<' hex tokens", () => {
  for (const stream of ["BT ".repeat(20_000), `BT ${"<".repeat(20_000)} ET`]) {
    const pdf = `%PDF-1.4\n1 0 obj << >> stream\n${stream}\nendstream\n%%EOF`;
    assert.equal(extractInlinePdfText(pdf), null);
    const ms = medianParseMs(pdf);
    assert.ok(ms < P1_3_CEILING_MS, `parsing ${stream.slice(0, 8)}… took ${ms.toFixed(1)}ms`);
  }
});
