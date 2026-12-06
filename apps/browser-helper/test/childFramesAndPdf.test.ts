import assert from "node:assert/strict";
import * as NodeHttp from "node:http";
import type { AddressInfo } from "node:net";
import { performance } from "node:perf_hooks";
import { deflateSync } from "node:zlib";
import { describe, it } from "vitest";
import { discoverBrowserExecutable } from "../src/browserDiscovery.ts";
import { extractInlinePdfText, resolveInlinePdfReadPage } from "../src/inlinePdf.ts";
import { isSensitiveOopifOrigin, type Observation } from "../src/observation.ts";
import { createChildFrameTracker } from "../src/pageFrames.ts";
import { executeTabOp } from "../src/tabActions.ts";
import { executeTabFetch } from "../src/tabFetch.ts";
import { TabGuardStore } from "../src/tabGuards.ts";
import { TabManager } from "../src/tabManager.ts";
import { scrubPopupUrl } from "../src/tabPopups.ts";

function startServer(handler: (req: NodeHttp.IncomingMessage, res: NodeHttp.ServerResponse) => void): Promise<{ server: NodeHttp.Server; url: string }> {
  return new Promise((resolve) => {
    const server = NodeHttp.createServer(handler);
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address() as AddressInfo;
      resolve({ server, url: `http://127.0.0.1:${addr.port}` });
    });
  });
}

describe("BD-201 & BT-K09: browser-helper child frames / cross-origin safe iframes & inline PDF read", () => {
  const discovery = discoverBrowserExecutable();

  it("enforces sensitive OOPIF origin fence identically to desktop", () => {
    assert.equal(isSensitiveOopifOrigin("https://pcmap.place.naver.com/restaurant/list"), false);
    assert.equal(isSensitiveOopifOrigin("https://postcode.map.daum.net/search"), false);
    assert.equal(isSensitiveOopifOrigin("https://pay.naver.com/checkout"), true);
    assert.equal(isSensitiveOopifOrigin("https://js.stripe.com/v3/elements"), true);
    assert.equal(isSensitiveOopifOrigin("https://accounts.google.com/gsi"), true);
    assert.equal(isSensitiveOopifOrigin("https://recaptcha.net/recaptcha"), true);
    assert.equal(isSensitiveOopifOrigin("https://auth.example.com/login"), true);
    assert.equal(isSensitiveOopifOrigin("data:text/html,hi"), true);
  });

  it.skipIf(!discovery.available)(
    "real headless Chromium: walks same-origin, srcdoc, and non-sensitive cross-origin child frames and clicks cross-origin child button",
    async () => {
      let childClicked = false;
      const childSrv = await startServer((req, res) => {
        if (req.url === "/clicked") {
          childClicked = true;
          res.writeHead(200, { "content-type": "text/plain" });
          res.end("ok");
          return;
        }
        res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
        res.end(`<!doctype html><html><body>
          <button id="place-btn" onclick="fetch('/clicked').then(() => { document.getElementById('status').textContent = 'Selected Cafe'; })">Blue Bottle Gangnam</button>
          <div id="status">Idle</div>
        </body></html>`);
      });

      const mainSrv = await startServer((req, res) => {
        if (req.url === "/same-origin-frame") {
          res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
          res.end(`<!doctype html><html><body><p>Same Origin Frame Text</p></body></html>`);
          return;
        }
        res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
        res.end(`<!doctype html><html><body>
          <h1>Main Map</h1>
          <iframe id="sameFrame" src="/same-origin-frame" width="300" height="120"></iframe>
          <iframe id="srcdocFrame" srcdoc="<p>Srcdoc Widget Text</p>" width="300" height="120"></iframe>
          <iframe id="searchIframe" src="${childSrv.url}/" width="400" height="200"></iframe>
        </body></html>`);
      });

      const manager = new TabManager({ allowLoopbackEgress: true });
      const threadKey = "local:thread-frames";
      try {
        const opened = await manager.handleTabRequest({
          id: `${manager.epoch}.c:1`,
          threadKey,
          request: { op: "open", url: `${mainSrv.url}/` },
        });
        assert.equal(opened.outcome.kind, "ok");
        const tabRef = opened.outcome.tabRef!;

        // Wait for child network iframes to finish loading after domcontentloaded
        await manager.handleTabRequest({
          id: `${manager.epoch}.c:w`,
          threadKey,
          request: { op: "wait_for", tabRef, condition: { text: "Blue Bottle Gangnam" }, timeoutMs: 3_000 },
        });

        const obsRes = await manager.handleTabRequest({
          id: `${manager.epoch}.c:2`,
          threadKey,
          request: { op: "observe", tabRef },
        });
        assert.equal(obsRes.outcome.kind, "ok");
        const obs = obsRes.outcome.value as Observation;

        // 1. Same-origin child frame walked
        assert.ok(
          obs.elements.some((el) => (el.text ?? el.name ?? "").includes("Same Origin Frame Text")),
          `same-origin iframe content must be observed, got elements: ${JSON.stringify(obs.elements)}`,
        );
        // 2. srcdoc child frame walked
        assert.ok(
          obs.elements.some((el) => (el.text ?? el.name ?? "").includes("Srcdoc Widget Text")),
          "srcdoc child frame content must be observed",
        );
        // 3. Cross-origin (distinct port) non-sensitive child frame walked & clickable!
        const childBtn = obs.elements.find((el) => el.role === "button" && (el.name ?? el.text ?? "").includes("Blue Bottle Gangnam"));
        assert.ok(childBtn, `cross-origin non-sensitive child button must be observed, frames=${JSON.stringify(obs.frames)}`);
        assert.notEqual(childBtn.frameId, "main");

        const clickRes = await manager.handleTabRequest({
          id: `${manager.epoch}.c:3`,
          threadKey,
          request: { op: "click", tabRef, target: { kind: "ref", elementRef: { frameId: childBtn.frameId, backendNodeId: childBtn.backendNodeId } } },
        });
        assert.equal(clickRes.outcome.kind, "ok");
        await new Promise((r) => setTimeout(r, 150));
        assert.equal(childClicked, true, "clicking cross-origin child frame button by elementRef must hit the button");
      } finally {
        await manager.shutdown();
        mainSrv.server.close();
        childSrv.server.close();
      }
    },
    15_000,
  );

  it.skipIf(!discovery.available)(
    "real headless Chromium (BT-K09): inline PDF read_page returns non-empty structured content instead of 0B",
    async () => {
      const pdfBytes = Buffer.from(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 144] /Contents 4 0 R >> endobj\n4 0 obj << /Length 44 >> stream\nBT /F1 12 Tf 20 100 Td (Headless PDF Proof) Tj ET\nendstream endobj\nxref\n0 5\n0000000000 65535 f \n0000000009 00000 n \n0000000058 00000 n \n0000000115 00000 n \n0000000197 00000 n \ntrailer << /Size 5 /Root 1 0 R >>\nstartxref\n291\n%%EOF\n",
        "latin1",
      );
      const pdfSrv = await startServer((_req, res) => {
        res.writeHead(200, { "content-type": "application/pdf", "content-length": String(pdfBytes.byteLength) });
        res.end(pdfBytes);
      });

      const manager = new TabManager({ allowLoopbackEgress: true });
      const threadKey = "local:thread-pdf";
      try {
        const opened = await manager.handleTabRequest({
          id: `${manager.epoch}.p:1`,
          threadKey,
          request: { op: "open", url: `${pdfSrv.url}/sample.pdf` },
        });
        assert.equal(opened.outcome.kind, "ok");
        const tabRef = opened.outcome.tabRef!;

        const readRes = await manager.handleTabRequest({
          id: `${manager.epoch}.p:2`,
          threadKey,
          request: { op: "read_page", tabRef },
        });
        assert.equal(readRes.outcome.kind, "ok");
        const val = readRes.outcome.value as { text: string; contentType?: string };
        assert.ok(val.text.length > 0, `inline PDF read_page must not return 0B text, got: ${JSON.stringify(val)}`);
      } finally {
        await manager.shutdown();
        pdfSrv.server.close();
      }
    },
    15_000,
  );

  it("P0-1 (pageFrames): blocks about:blank and about:srcdoc children of sensitive or opaque parent frames", async () => {
    const evaluatedUrls: string[] = [];
    const makeFakeFrame = (url: string, parent: unknown | null) => ({
      url: () => url,
      parentFrame: () => parent,
      isDetached: () => false,
      frameElement: async () => ({ boundingBox: async () => ({ x: 10, y: 10, width: 300, height: 200 }) }),
      evaluate: async () => {
        evaluatedUrls.push(url);
        return {
          url,
          title: "",
          frames: [],
          elements: [{ frameId: "x", backendNodeId: 1, parentBackendNodeId: null, role: "text", text: "LEAKED_CHILD_TEXT" }],
          omittedCap: 0,
        };
      },
    });
    const mainFrame = makeFakeFrame("https://shop.example/checkout", null);
    const stripeFrame = makeFakeFrame("https://js.stripe.com/v3/elements", mainFrame);
    const stripeBlank = makeFakeFrame("about:blank", stripeFrame);
    const stripeSrcdoc = makeFakeFrame("about:srcdoc", stripeBlank);
    const opaqueFrame = makeFakeFrame("data:text/html,hi", mainFrame);
    const opaqueBlank = makeFakeFrame("about:blank", opaqueFrame);

    let epoch = 1;
    const tracker = createChildFrameTracker(1_000_000, () => ++epoch);
    const frames: Array<{ frameId: string; parentFrameId: string | null; url?: string; omitted?: string }> = [
      { frameId: "main", parentFrameId: null, url: "https://shop.example/checkout" },
    ];
    const elements: Array<{ text?: string }> = [];
    await tracker.collectChildFrames({
      page: {
        mainFrame: () => mainFrame,
        frames: () => [mainFrame, stripeFrame, stripeBlank, stripeSrcdoc, opaqueFrame, opaqueBlank],
      } as never,
      topUrl: "https://shop.example/checkout",
      maxElements: 100,
      frames: frames as never,
      elements: elements as never,
    });

    assert.deepEqual(evaluatedUrls, [], `must never evaluate sensitive/opaque/blank descendant frames, ran on: ${JSON.stringify(evaluatedUrls)}`);
    assert.equal(elements.length, 0, "zero elements may leak from sensitive/opaque descendants");
    assert.equal(
      frames.filter((f) => f.frameId !== "main").every((f) => f.omitted === "cross_origin"),
      true,
    );
  });

  it("P0-2 (inlinePdf + tabFetch): redacts static + dynamic secrets inside FlateDecode PDF streams and enforces isSecretFenced gate", async () => {
    const staticSecret = ["ghp", "123456789012345678901234567890123456"].join("_");
    const dynamicSecret = "thread_secret_password_77665544";
    const deflated = deflateSync(Buffer.from(`BT /F1 12 Tf (Secret Report ${staticSecret} ${dynamicSecret}) Tj ET`, "latin1"));
    const compressedPdf = Buffer.concat([
      Buffer.from(`%PDF-1.5\n1 0 obj << /Filter /FlateDecode /Length ${deflated.byteLength} >> stream\n`, "latin1"),
      deflated,
      Buffer.from("\nendstream endobj\n%%EOF", "latin1"),
    ]).toString("latin1");

    const guards = new TabGuardStore();
    guards.registerTab("t1", "local:thread-pdf-sec");
    guards.recordSecretValues("local:thread-pdf-sec", [dynamicSecret]);

    let fetchCount = 0;
    const fakePage = {
      url: () => "https://docs.example/secret.pdf",
      title: async () => "Secret PDF",
      isClosed: () => false,
      collectObservationDraft: async (input: { ref: unknown; surfaceGeneration: number }) => ({
        ref: input.ref,
        surfaceGeneration: input.surfaceGeneration,
        url: "https://docs.example/secret.pdf",
        title: "Secret PDF",
        contentType: "application/pdf" as const,
        frames: [{ frameId: "main", parentFrameId: null, url: "https://docs.example/secret.pdf" }],
        elements: [],
        omittedCap: 0,
      }),
      sendCdp: async () => ({ frameTree: { frame: { loaderId: "loader-1" } } }),
      collectDynamicSecrets: async () => ({ cookies: [], sensitiveValues: [] }),
      evaluateExpression: async () => {
        fetchCount += 1;
        return {
          ok: true as const,
          value: {
            kind: "ok",
            url: "https://docs.example/secret.pdf",
            status: 200,
            ok: true,
            contentType: "application/pdf",
            body: compressedPdf,
            byteLength: compressedPdf.length,
            truncated: false,
          },
        };
      },
    };

    const obs = {
      version: 1,
      ref: { threadId: "local:thread-pdf-sec", tabId: "t1", generation: 1 },
      surfaceGeneration: 1,
      url: "https://docs.example/secret.pdf",
      title: "Secret PDF",
      contentType: "application/pdf",
      frames: [{ frameId: "main", parentFrameId: null, url: "https://docs.example/secret.pdf" }],
      elements: [],
      truncated: false,
      omitted: { total: 0, byReason: {} },
      limits: { maxElements: 100, maxTextChars: 10000, maxFrames: 10, maxSelected: 10, maxNameChars: 100, maxRunChars: 1000, maxUrlChars: 1000 },
    } as unknown as Observation;

    const resolved = await resolveInlinePdfReadPage({
      obs,
      page: { url: obs.url, title: obs.title, text: "", truncated: false, omitted: { total: 0, byReason: {} } },
      fetchPdf: (url) =>
        executeTabFetch(
          {
            page: fakePage as never,
            allowLoopbackEgress: true,
            remainingMs: () => 5_000,
            fitsValueBudget: () => true,
            extraSecrets: guards.secretsForThread("local:thread-pdf-sec"),
            extractPdf: true,
          } as never,
          { url, format: "text" },
        ),
    });

    assert.ok(!("kind" in resolved), `expected ReadPageResult, got: ${JSON.stringify(resolved)}`);
    const pageText = (resolved as { text: string }).text;
    assert.ok(pageText.includes("Secret Report"), `expected readable non-secret text, got: ${pageText}`);
    assert.ok(!pageText.includes(staticSecret), `static secret inside FlateDecode PDF must be redacted, got: ${pageText}`);
    assert.ok(!pageText.includes(dynamicSecret), `dynamic secret inside FlateDecode PDF must be redacted, got: ${pageText}`);

    // Now test secret fence refusal directly through executeTabAction("read_page")
    guards.activateSecretFence("t1", "https://docs.example", "loader-1");
    const beforeFenced = fetchCount;
    const fencedOutcome = await executeTabOp({
      tab: {
        ref: { threadId: "local:thread-pdf-sec", tabId: "t1", generation: 1 },
        page: fakePage as never,
        surfaceGeneration: 1,
        logs: [],
        droppedLogs: 0,
        guards,
        allowLoopbackEgress: true,
        touch: () => undefined,
        clearPendingDialog: () => undefined,
      } as never,
      requestId: "req-fenced-pdf",
      op: "read_page",
      request: { op: "read_page" },
      deadline: Date.now() + 5_000,
      monotonicNow: () => Date.now(),
      allowLoopbackEgress: true,
    });
    assert.deepEqual(fencedOutcome, { kind: "refused", reason: "redaction_refused" });
    assert.equal(fetchCount, beforeFenced, "secret-fenced read_page must never invoke executeTabFetch");
  });

  it("P1-3 (ReDoS): extractInlinePdfText handles 20,000 repeated unclosed BT tokens in < 50ms", () => {
    const hostilePdf = `%PDF-1.4\n1 0 obj << >> stream\n${"BT ".repeat(20_000)}\nendstream\n%%EOF`;
    const started = performance.now();
    const out = extractInlinePdfText(hostilePdf);
    const elapsedMs = performance.now() - started;
    assert.equal(out, null);
    assert.ok(elapsedMs < 50, `extractInlinePdfText must finish in < 50ms, took ${elapsedMs.toFixed(1)}ms`);
  });

  it("P2 polish: scrubPopupUrl strips query/fragment on non-http(s) URLs", () => {
    assert.equal(scrubPopupUrl("about:blank?code=SECRET#tok=1"), "about:blank");
    assert.equal(scrubPopupUrl("custom://cb?token=SECRET#frag"), "custom://cb");
  });
});
