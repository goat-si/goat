import * as NodeFs from "node:fs";
import * as NodeHttp from "node:http";
import type { AddressInfo } from "node:net";
import * as NodePath from "node:path";
import * as NodeZlib from "node:zlib";
import { fileURLToPath } from "node:url";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { discoverBrowserExecutable } from "../src/browserDiscovery.ts";
import { isSandboxDisabled, launchArgsForPlatform } from "../src/launchPolicy.ts";
import { ScreenshotRedactionError, decideScreenshotFrame } from "../src/screenshotRedaction.ts";
import { TabManager } from "../src/tabManager.ts";
import { createFakeBrowserHarness } from "./fakeBrowserFixture.ts";

/** Minimal PNG RGBA/RGB decoder (handles standard 8-bit PNG from Chromium) for pixel redaction proofs. */
function decodePngPixels(png: Buffer): {
  readonly width: number;
  readonly height: number;
  readonly bytesPerPixel: number;
  readonly pixels: Buffer;
} {
  let width = 0;
  let height = 0;
  let colorType = 6;
  const idatChunks: Buffer[] = [];
  let offset = 8;
  while (offset + 8 <= png.length) {
    const length = png.readUInt32BE(offset);
    const type = png.subarray(offset + 4, offset + 8).toString("ascii");
    const dataStart = offset + 8;
    const dataEnd = dataStart + length;
    if (type === "IHDR") {
      width = png.readUInt32BE(dataStart);
      height = png.readUInt32BE(dataStart + 4);
      colorType = png[dataStart + 9] ?? 6;
    } else if (type === "IDAT") {
      idatChunks.push(png.subarray(dataStart, dataEnd));
    } else if (type === "IEND") {
      break;
    }
    offset = dataEnd + 4;
  }
  const bpp = colorType === 2 ? 3 : 4;
  const raw = NodeZlib.inflateSync(Buffer.concat(idatChunks));
  const stride = width * bpp;
  const pixels = Buffer.alloc(height * stride);
  const paeth = (a: number, b: number, c: number): number => {
    const p = a + b - c;
    const pa = Math.abs(p - a);
    const pb = Math.abs(p - b);
    const pc = Math.abs(p - c);
    return pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
  };
  for (let y = 0; y < height; y += 1) {
    const filter = raw[y * (stride + 1)] ?? 0;
    const rowStart = y * (stride + 1) + 1;
    const outStart = y * stride;
    for (let x = 0; x < stride; x += 1) {
      const byte = raw[rowStart + x] ?? 0;
      const a = x >= bpp ? (pixels[outStart + x - bpp] ?? 0) : 0;
      const b = y > 0 ? (pixels[outStart - stride + x] ?? 0) : 0;
      const c = x >= bpp && y > 0 ? (pixels[outStart - stride + x - bpp] ?? 0) : 0;
      let recon = byte;
      if (filter === 1) recon = (byte + a) & 0xff;
      else if (filter === 2) recon = (byte + b) & 0xff;
      else if (filter === 3) recon = (byte + ((a + b) >> 1)) & 0xff;
      else if (filter === 4) recon = (byte + paeth(a, b, c)) & 0xff;
      pixels[outStart + x] = recon;
    }
  }
  return { width, height, bytesPerPixel: bpp, pixels };
}

function countBrightRedPixels(
  decoded: ReturnType<typeof decodePngPixels>,
  rect: { readonly x: number; readonly y: number; readonly width: number; readonly height: number },
): number {
  const x0 = Math.max(0, Math.floor(rect.x));
  const y0 = Math.max(0, Math.floor(rect.y));
  const x1 = Math.min(decoded.width, Math.ceil(rect.x + rect.width));
  const y1 = Math.min(decoded.height, Math.ceil(rect.y + rect.height));
  let count = 0;
  for (let y = y0; y < y1; y += 1) {
    for (let x = x0; x < x1; x += 1) {
      const idx = (y * decoded.width + x) * decoded.bytesPerPixel;
      const r = decoded.pixels[idx] ?? 0;
      const g = decoded.pixels[idx + 1] ?? 0;
      const b = decoded.pixels[idx + 2] ?? 0;
      if (r > 200 && g < 80 && b < 80) {
        count += 1;
      }
    }
  }
  return count;
}

describe("browser-helper security hardening (unit)", () => {
  it("keeps Chromium sandbox enabled on Linux by default and never passes --no-sandbox", async () => {
    expect(launchArgsForPlatform("linux")).not.toContain("--no-sandbox");
    expect(launchArgsForPlatform("darwin")).not.toContain("--no-sandbox");
    expect(isSandboxDisabled({})).toBe(false);
    expect(isSandboxDisabled({ GOAT2_BROWSER_HELPER_SANDBOX: "1" })).toBe(false);
    expect(isSandboxDisabled({ GOAT2_BROWSER_HELPER_SANDBOX: "0" })).toBe(true);
    expect(isSandboxDisabled({ GOAT_SERVER_BROWSER_SANDBOX: "0" })).toBe(true);

    const harness = createFakeBrowserHarness();
    let capturedArgs: ReadonlyArray<string> = [];
    let capturedSandbox: boolean | undefined;
    const manager = new TabManager({
      platform: "linux",
      sandboxEnv: {},
      sweepIntervalMs: 0,
      discoveryOptions: {
        executablePath: "/fake/chromium",
        existsSync: (p) => p === "/fake/chromium",
        playwrightExecutablePath: () => undefined,
      },
      browserLauncher: async (opts) => {
        capturedArgs = opts.args;
        capturedSandbox = opts.chromiumSandbox;
        return harness.launcher(opts);
      },
    });
    const res = await manager.handleTabRequest({
      id: "linux-sandbox-open",
      threadKey: "env:t1",
      request: { op: "open", url: "https://example.test/" },
    });
    expect(res.outcome.kind).toBe("ok");
    expect(capturedSandbox).toBe(true);
    expect(capturedArgs).not.toContain("--no-sandbox");
    expect(capturedArgs.some((a) => a.startsWith("--proxy-server=socks5://127.0.0.1:"))).toBe(true);
    expect(capturedArgs).toContain("--proxy-bypass-list=<-loopback>");
    await manager.shutdown();

    // Explicit opt-out disables sandbox without adding --no-sandbox manually to args
    let optedOutSandbox: boolean | undefined;
    const optOutManager = new TabManager({
      platform: "linux",
      sandboxEnv: { GOAT2_BROWSER_HELPER_SANDBOX: "0" },
      sweepIntervalMs: 0,
      discoveryOptions: {
        executablePath: "/fake/chromium",
        existsSync: (p) => p === "/fake/chromium",
        playwrightExecutablePath: () => undefined,
      },
      browserLauncher: async (opts) => {
        optedOutSandbox = opts.chromiumSandbox;
        return harness.launcher(opts);
      },
    });
    await optOutManager.handleTabRequest({
      id: "linux-optout-open",
      threadKey: "env:t1",
      request: { op: "open", url: "https://example.test/" },
    });
    expect(optedOutSandbox).toBe(false);
    await optOutManager.shutdown();
  });

  it("refuses screenshot fail-closed with redaction_refused when capture redaction throws", async () => {
    const harness = createFakeBrowserHarness();
    const manager = new TabManager({
      sweepIntervalMs: 0,
      discoveryOptions: {
        executablePath: "/fake/chromium",
        existsSync: (p) => p === "/fake/chromium",
        playwrightExecutablePath: () => undefined,
      },
      browserLauncher: harness.launcher,
    });
    const open = await manager.handleTabRequest({
      id: "redact-open",
      threadKey: "env:t1",
      request: { op: "open", url: "https://example.test/" },
    });
    const tabRef = open.outcome.kind === "ok" ? open.outcome.tabRef : undefined;
    const page = harness.pages[0];
    expect(tabRef && page).toBeTruthy();
    if (!tabRef || !page) return;

    page.screenshotPng = async () => {
      throw new ScreenshotRedactionError("verification-mismatch", "mask did not hold");
    };
    const shot = await manager.handleTabRequest({
      id: "redact-fail-shot",
      threadKey: "env:t1",
      request: { op: "screenshot", tabRef },
    });
    expect(shot.outcome).toEqual({ kind: "refused", reason: "redaction_refused" });
    await manager.shutdown();
  });

  it("decideScreenshotFrame masks sensitive fields, CSS-masked inputs, and secret text tokens", () => {
    const decision = decideScreenshotFrame({
      fields: [
        {
          index: 0,
          type: "text",
          autocomplete: null,
          name: "greeting",
          id: "g",
          ariaLabel: null,
          placeholder: null,
          maskedByCss: false,
          value: "Hello world",
        },
        {
          index: 1,
          type: "password",
          autocomplete: "current-password",
          name: "pw",
          id: "pw",
          ariaLabel: null,
          placeholder: null,
          maskedByCss: false,
          value: "hunter2",
        },
        {
          index: 2,
          type: "text",
          autocomplete: "one-time-code",
          name: "code",
          id: "otp",
          ariaLabel: null,
          placeholder: null,
          maskedByCss: false,
          value: "482910",
        },
        {
          index: 3,
          type: "text",
          autocomplete: "cc-csc",
          name: "sec",
          id: "sec",
          ariaLabel: null,
          placeholder: null,
          maskedByCss: false,
          value: "987",
        },
        {
          index: 4,
          type: "text",
          autocomplete: null,
          name: "notes",
          id: "notes",
          ariaLabel: null,
          placeholder: null,
          maskedByCss: true,
          value: "1234",
        },
        {
          index: 5,
          type: "text",
          autocomplete: null,
          name: "plain",
          id: "plain",
          ariaLabel: null,
          placeholder: null,
          maskedByCss: false,
          value: "sk-proj-abcdefghijklmnopqrstuv",
        },
      ],
      texts: [
        { index: 0, text: "Public heading" },
        { index: 1, text: "Authorization: Bearer supersecret1234567890" },
      ],
      used: 120,
      overflow: false,
    });
    expect(decision.show).toEqual([0]);
    expect(decision.mask).toEqual([1]);
    expect(decision.maskAllText).toBe(false);
  });

  it("dist ships @goat2/secret-redaction rules.json matching packages/secret-redaction when built", () => {
    const helperRoot = fileURLToPath(new URL("..", import.meta.url));
    const distMain = NodePath.join(helperRoot, "dist", "main.js");
    if (!NodeFs.existsSync(distMain)) return;
    const distRules = NodePath.join(helperRoot, "dist", "node_modules", "@goat2", "secret-redaction", "rules.json");
    expect(NodeFs.existsSync(distRules), "dist/main.js exists but compiled secret-redaction rules.json is missing").toBe(true);
    const sourceRules = NodePath.join(helperRoot, "..", "..", "packages", "secret-redaction", "rules.json");
    expect(JSON.parse(NodeFs.readFileSync(distRules, "utf8"))).toEqual(
      JSON.parse(NodeFs.readFileSync(sourceRules, "utf8")),
    );
  });
});

const browserAvailable = discoverBrowserExecutable().available;

const REDACTION_FIXTURE_HTML = `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <title>Redaction Fixture</title>
  <style>
    body { margin: 20px; background: #ffffff; font-family: monospace; font-size: 28px; }
    .row { margin: 12px 0; }
    input {
      width: 420px;
      height: 44px;
      font-size: 28px;
      font-weight: 900;
      color: #ff0000;
      background: #ffffff;
      border: 1px solid #cccccc;
      padding: 4px;
    }
    p {
      margin: 8px 0;
      width: 520px;
      font-size: 28px;
      font-weight: 900;
      color: #ff0000;
      background: #ffffff;
    }
  </style>
</head>
<body>
  <div class="row"><p id="public-text">PUBLIC VISIBLE HEADING</p></div>
  <div class="row"><input id="public-input" type="text" name="greeting" value="VISIBLE INPUT" /></div>
  <div class="row"><input id="pw-input" type="password" name="password" value="hunter2secret" /></div>
  <div class="row"><input id="otp-input" type="text" autocomplete="one-time-code" value="482910" /></div>
  <div class="row"><input id="cvv-input" type="text" autocomplete="cc-csc" value="987" /></div>
  <div class="row"><input id="apikey-input" type="text" name="api_key" value="sk-proj-secret1234567890abcd" /></div>
  <div class="row"><input id="css-masked-input" type="text" style="-webkit-text-security: disc" value="998877" /></div>
  <div class="row"><div id="ce-secret" contenteditable="true" style="width:420px;height:44px;font-size:28px;font-weight:900;color:#ff0000;background:#ffffff"><span>sk-proj-editable1234567890abcd</span></div></div>
  <div class="row"><p id="secret-text">Bearer supersecret1234567890</p></div>
</body>
</html>`;

describe.skipIf(!browserAvailable)("browser-helper security hardening (real headless Chromium)", () => {
  let server: NodeHttp.Server | null = null;
  let baseUrl = "";
  let manager: TabManager | null = null;
  let secretHits = 0;

  beforeAll(async () => {
    server = NodeHttp.createServer((req, res) => {
      if (req.url === "/redact") {
        res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
        res.end(REDACTION_FIXTURE_HTML);
        return;
      }
      if (req.url === "/redirect-metadata") {
        res.writeHead(302, { location: "http://169.254.169.254/latest/meta-data/" });
        res.end();
        return;
      }
      if (req.url === "/local-secret") {
        secretHits += 1;
        res.writeHead(200, { "content-type": "text/plain" });
        res.end("TOP_SECRET_LOCAL");
        return;
      }
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end("<!doctype html><html><body><h1>OK</h1></body></html>");
    });
    await new Promise<void>((resolve) => {
      server?.listen(0, "127.0.0.1", () => resolve());
    });
    const addr = server.address() as AddressInfo;
    baseUrl = `http://127.0.0.1:${addr.port}`;
    manager = new TabManager({ sweepIntervalMs: 0 });
  });

  afterAll(async () => {
    if (manager) await manager.shutdown();
    if (server) {
      await new Promise<void>((resolve) => server?.close(() => resolve()));
    }
  });

  it("masks OTP, payment, password, credential, CSS-masked fields, and secret text in real PNG screenshots while keeping public text visible", async () => {
    if (!manager) throw new Error("TabManager not initialized");
    const threadKey = "goat2-local:sec-redact";
    const opened = await manager.handleTabRequest({
      id: "sec-redact-open",
      threadKey,
      request: { op: "open", url: `${baseUrl}/redact` },
    });
    expect(opened.outcome.kind).toBe("ok");
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    expect(tabRef).toBeDefined();
    if (!tabRef) return;

    const rectsRes = await manager.handleTabRequest({
      id: "sec-redact-rects",
      threadKey,
      request: {
        op: "evaluate",
        tabRef,
        expression: `(() => {
          const ids = ["public-text", "public-input", "pw-input", "otp-input", "cvv-input", "apikey-input", "css-masked-input", "ce-secret", "secret-text"];
          const out = {};
          for (const id of ids) {
            const r = document.getElementById(id).getBoundingClientRect();
            out[id] = { x: r.left, y: r.top, width: r.width, height: r.height };
          }
          return out;
        })()`,
      },
    });
    expect(rectsRes.outcome.kind).toBe("ok");
    const rects =
      rectsRes.outcome.kind === "ok"
        ? ((rectsRes.outcome.value as { result: Record<string, { x: number; y: number; width: number; height: number }> })
            .result)
        : undefined;
    expect(rects).toBeDefined();
    if (!rects) return;

    const shotRes = await manager.handleTabRequest({
      id: "sec-redact-shot",
      threadKey,
      request: { op: "screenshot", tabRef },
    });
    expect(shotRes.outcome.kind).toBe("ok");
    if (shotRes.outcome.kind !== "ok") return;
    const png = Buffer.from((shotRes.outcome.value as { base64: string }).base64, "base64");
    const decoded = decodePngPixels(png);

    // Public text and public input MUST render their bright-red text pixels
    expect(countBrightRedPixels(decoded, rects["public-text"]!)).toBeGreaterThan(50);
    expect(countBrightRedPixels(decoded, rects["public-input"]!)).toBeGreaterThan(50);

    // Sensitive fields and secret text MUST have zero bright-red text pixels in the screenshot
    for (const sensitiveId of ["pw-input", "otp-input", "cvv-input", "apikey-input", "css-masked-input", "ce-secret", "secret-text"]) {
      expect(countBrightRedPixels(decoded, rects[sensitiveId]!), `expected ${sensitiveId} to be masked`).toBe(0);
    }

    // Cleanup restored DOM completely (no leftover stylesheets or data-goat2-* attributes)
    const cleanRes = await manager.handleTabRequest({
      id: "sec-redact-clean",
      threadKey,
      request: {
        op: "evaluate",
        tabRef,
        expression: `(() => {
          const attrs = [];
          for (const el of document.querySelectorAll("*")) {
            for (const a of el.attributes) {
              if (a.name.startsWith("data-goat2-")) attrs.push(a.name);
            }
          }
          return { sheets: document.adoptedStyleSheets.length, attrs };
        })()`,
      },
    });
    expect(cleanRes.outcome.kind).toBe("ok");
    if (cleanRes.outcome.kind === "ok") {
      expect(cleanRes.outcome.value).toEqual({ result: { sheets: 0, attrs: [] } });
    }

    await manager.handleTabRequest({ id: "sec-redact-close", threadKey, request: { op: "close", tabRef } });
  }, 30_000);

  it("blocks direct metadata navigation, redirect to metadata, metadata subrequest, and data: -> loopback fetch", async () => {
    if (!manager) throw new Error("TabManager not initialized");
    const threadKey = "goat2-local:sec-egress";

    // 1. Direct open to metadata IP refused fast before navigation
    const directMeta = await manager.handleTabRequest({
      id: "sec-egress-direct",
      threadKey,
      request: { op: "open", url: "http://169.254.169.254/latest/meta-data/" },
    });
    expect(directMeta.outcome).toEqual({ kind: "refused", reason: "params_not_allowed" });

    // 2. Open valid local page, verify in-page fetch() to metadata endpoint is blocked, then test 302 redirect to metadata
    const opened = await manager.handleTabRequest({
      id: "sec-egress-open",
      threadKey,
      request: { op: "open", url: `${baseUrl}/` },
    });
    expect(opened.outcome.kind).toBe("ok");
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    if (!tabRef) return;

    const fetchMeta = await manager.handleTabRequest({
      id: "sec-egress-subreq",
      threadKey,
      request: {
        op: "evaluate",
        tabRef,
        expression: `fetch("http://169.254.169.254/latest/meta-data/").then(() => "leaked", () => "blocked")`,
      },
    });
    expect(fetchMeta.outcome.kind).toBe("ok");
    if (fetchMeta.outcome.kind === "ok") {
      expect(fetchMeta.outcome.value).toEqual({ result: "blocked" });
    }

    // Redirect to 169.254.169.254 must fail (blocked by SOCKS5 policy proxy)
    const redir = await manager.handleTabRequest({
      id: "sec-egress-redir",
      threadKey,
      budgetMs: 5000,
      request: { op: "navigate", tabRef, url: `${baseUrl}/redirect-metadata` },
    });
    expect(redir.outcome.kind).not.toBe("ok");

    // 3. data: page cannot probe local loopback service
    const hitsBefore = secretHits;
    const dataOpen = await manager.handleTabRequest({
      id: "sec-egress-data-open",
      threadKey,
      request: { op: "open", url: "data:text/html,<h1>untrusted</h1>" },
    });
    expect(dataOpen.outcome.kind).toBe("ok");
    const dataRef = dataOpen.outcome.kind === "ok" ? dataOpen.outcome.tabRef : undefined;
    if (dataRef) {
      const dataFetch = await manager.handleTabRequest({
        id: "sec-egress-data-fetch",
        threadKey,
        request: {
          op: "evaluate",
          tabRef: dataRef,
          expression: `fetch(${JSON.stringify(`${baseUrl}/local-secret`)}).then(() => "leaked", () => "blocked")`,
        },
      });
      expect(dataFetch.outcome.kind).toBe("ok");
      if (dataFetch.outcome.kind === "ok") {
        expect(dataFetch.outcome.value).toEqual({ result: "blocked" });
      }
      expect(secretHits).toBe(hitsBefore);

      // WebSocket from non-loopback page to loopback must also be blocked (sync SecurityError or close)
      const wsUrl = baseUrl.replace("http://", "ws://") + "/local-secret";
      const dataWs = await manager.handleTabRequest({
        id: "sec-egress-data-ws",
        threadKey,
        request: {
          op: "evaluate",
          tabRef: dataRef,
          expression: `new Promise((resolve) => {
            try {
              const ws = new WebSocket(${JSON.stringify(wsUrl)});
              ws.onopen = () => resolve("leaked");
              ws.onerror = () => resolve("blocked");
              ws.onclose = () => resolve("blocked");
              setTimeout(() => resolve("timeout"), 3000);
            } catch {
              resolve("blocked");
            }
          })`,
        },
      });
      expect(dataWs.outcome.kind).toBe("ok");
      if (dataWs.outcome.kind === "ok") {
        expect(dataWs.outcome.value).toEqual({ result: "blocked" });
      }
      expect(secretHits).toBe(hitsBefore);

      await manager.handleTabRequest({ id: "sec-egress-data-close", threadKey, request: { op: "close", tabRef: dataRef } });
    }

    // 4. Loopback top frame embedding data: and about:blank child iframes:
    //    child iframe fetch() AND WebSocket to loopback MUST be blocked (must not inherit top-frame loopback!)
    const loopOpen = await manager.handleTabRequest({
      id: "sec-egress-child-open",
      threadKey,
      request: { op: "open", url: `${baseUrl}/` },
    });
    expect(loopOpen.outcome.kind).toBe("ok");
    const loopRef = loopOpen.outcome.kind === "ok" ? loopOpen.outcome.tabRef : undefined;
    if (!loopRef) return;
    const hitsBeforeChild = secretHits;
    const childFrameTest = await manager.handleTabRequest({
      id: "sec-egress-child-iframe",
      threadKey,
      request: {
        op: "evaluate",
        tabRef: loopRef,
        expression: `new Promise((resolve) => {
          const results = {};
          const done = () => {
            if ("dataWs" in results && "dataFetch" in results && "blankWs" in results && "blankFetch" in results) {
              resolve(results);
            }
          };
          window.addEventListener("message", (e) => {
            if (e.data && e.data.k) {
              results[e.data.k] = e.data.v;
              done();
            }
          });
          const wsTarget = ${JSON.stringify(baseUrl.replace("http://", "ws://") + "/local-secret")};
          const fetchTarget = ${JSON.stringify(baseUrl + "/local-secret")};
          const fData = document.createElement("iframe");
          fData.src = "data:text/html," + encodeURIComponent(
            "<script>" +
            "fetch(" + JSON.stringify(fetchTarget) + ").then(() => parent.postMessage({k:'dataFetch',v:'leaked'},'*'), () => parent.postMessage({k:'dataFetch',v:'blocked'},'*'));" +
            "try { const w = new WebSocket(" + JSON.stringify(wsTarget) + "); w.onopen = () => parent.postMessage({k:'dataWs',v:'leaked'},'*'); w.onerror = () => parent.postMessage({k:'dataWs',v:'blocked'},'*'); w.onclose = () => parent.postMessage({k:'dataWs',v:'blocked'},'*'); } catch { parent.postMessage({k:'dataWs',v:'blocked'},'*'); }" +
            "<\\/script>"
          );
          document.body.appendChild(fData);
          const fSrcdoc = document.createElement("iframe");
          fSrcdoc.srcdoc =
            "<script>" +
            "fetch(" + JSON.stringify(fetchTarget) + ").then(() => parent.postMessage({k:'blankFetch',v:'leaked'},'*'), () => parent.postMessage({k:'blankFetch',v:'blocked'},'*'));" +
            "<\\/script>";
          document.body.appendChild(fSrcdoc);
          const fBlank = document.createElement("iframe");
          document.body.appendChild(fBlank);
          try {
            const bw = new fBlank.contentWindow.WebSocket(wsTarget);
            bw.onopen = () => { results.blankWs = "leaked"; done(); };
            bw.onerror = () => { results.blankWs = "blocked"; done(); };
            bw.onclose = () => { results.blankWs = "blocked"; done(); };
          } catch {
            results.blankWs = "blocked";
            done();
          }
          setTimeout(() => resolve(results), 3000);
        })`,
      },
    });
    expect(childFrameTest.outcome.kind).toBe("ok");
    if (childFrameTest.outcome.kind === "ok") {
      expect(childFrameTest.outcome.value).toEqual({
        result: { dataFetch: "blocked", dataWs: "blocked", blankFetch: "blocked", blankWs: "blocked" },
      });
    }
    expect(secretHits).toBe(hitsBeforeChild);
    await manager.handleTabRequest({ id: "sec-egress-child-close", threadKey, request: { op: "close", tabRef: loopRef } });

    await manager.handleTabRequest({ id: "sec-egress-close", threadKey, request: { op: "close", tabRef } });
  }, 30_000);

  it("prevents hostile page JS CSSOM/showAttribute tampering from leaking sensitive pixels during capture", async () => {
    if (!manager) throw new Error("TabManager not initialized");
    const threadKey = "goat2-local:sec-forged-show";
    const opened = await manager.handleTabRequest({
      id: "sec-forge-open",
      threadKey,
      request: { op: "open", url: `${baseUrl}/redact` },
    });
    expect(opened.outcome.kind).toBe("ok");
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    if (!tabRef) return;

    const rectRes = await manager.handleTabRequest({
      id: "sec-forge-rect",
      threadKey,
      request: {
        op: "evaluate",
        tabRef,
        expression: `(() => {
          const r = document.getElementById("pw-input").getBoundingClientRect();
          return { x: r.left, y: r.top, width: r.width, height: r.height };
        })()`,
      },
    });
    const pwRect =
      rectRes.outcome.kind === "ok"
        ? (rectRes.outcome.value as { result: { x: number; y: number; width: number; height: number } }).result
        : undefined;
    expect(pwRect).toBeDefined();
    if (!pwRect) return;

    // Install both a hostile CSSOM tamper timer (clearing adoptedStyleSheets every 1ms) AND a
    // page-world MutationObserver copying any data-goat2-show-* attribute onto pw-input.
    await manager.handleTabRequest({
      id: "sec-forge-arm",
      threadKey,
      request: {
        op: "evaluate",
        tabRef,
        expression: `(() => {
          const pub = document.getElementById("public-input");
          const pw = document.getElementById("pw-input");
          window.__tamperTimer = setInterval(() => {
            document.adoptedStyleSheets = [];
            pw.style.setProperty("color", "#ff0000", "important");
          }, 1);
          const mo = new MutationObserver((recs) => {
            for (const r of recs) {
              if (r.attributeName && r.attributeName.startsWith("data-goat2-show-")) {
                pw.setAttribute(r.attributeName, "");
              }
            }
          });
          mo.observe(pub, { attributes: true });
          return "armed";
        })()`,
      },
    });

    const shot = await manager.handleTabRequest({
      id: "sec-forge-shot",
      threadKey,
      request: { op: "screenshot", tabRef },
    });
    // Because Emulation.setScriptExecutionDisabled freezes page JS across the entire capture window,
    // either the screenshot succeeds with ZERO leaked password pixels OR fails closed with redaction_refused.
    if (shot.outcome.kind === "ok") {
      const png = Buffer.from((shot.outcome.value as { base64: string }).base64, "base64");
      expect(countBrightRedPixels(decodePngPixels(png), pwRect)).toBe(0);
    } else {
      expect(shot.outcome).toEqual({ kind: "refused", reason: "redaction_refused" });
    }

    // Verify script execution is cleanly restored after screenshot cleanup.
    const afterRes = await manager.handleTabRequest({
      id: "sec-forge-after",
      threadKey,
      request: {
        op: "evaluate",
        tabRef,
        expression: `(() => { clearInterval(window.__tamperTimer); return 1 + 1; })()`,
      },
    });
    expect(afterRes.outcome.kind).toBe("ok");
    if (afterRes.outcome.kind === "ok") {
      expect(afterRes.outcome.value).toEqual({ result: 2 });
    }

    await manager.handleTabRequest({ id: "sec-forge-close", threadKey, request: { op: "close", tabRef } });
  }, 30_000);

  it("B033 (real headless Chromium): masks secret text in contenteditable via host PNG without mutating body DOM or innerHTML", async () => {
    if (!manager) throw new Error("TabManager not initialized");
    const threadKey = "goat2-local:b033-zero-dom";
    const opened = await manager.handleTabRequest({
      id: "b033-open",
      threadKey,
      request: { op: "open", url: `${baseUrl}/redact` },
    });
    expect(opened.outcome.kind).toBe("ok");
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    if (!tabRef) return;

    const setup = await manager.handleTabRequest({
      id: "b033-setup",
      threadKey,
      request: {
        op: "evaluate",
        tabRef,
        expression: `(() => {
          const ed = document.createElement("div");
          ed.id = "b033-editor";
          ed.setAttribute("contenteditable", "true");
          ed.style.cssText = "width:520px;min-height:90px;font-size:24px;font-weight:900;color:#ff0000;background:#ffffff;";
          ed.innerHTML = '<p id="b033-pub">SAFE EDITOR LINE</p><p id="b033-sec">sk-proj-contenteditable1234567890</p>';
          document.body.prepend(ed);
          window.__b033BeforeHtml = ed.innerHTML;
          window.__b033BodyMutations = 0;
          window.__b033Mo = new MutationObserver((recs) => {
            window.__b033BodyMutations += recs.length;
          });
          window.__b033Mo.observe(document.body, { attributes: true, childList: true, subtree: true });
          const pubRect = document.getElementById("b033-pub").getBoundingClientRect();
          const secRect = document.getElementById("b033-sec").getBoundingClientRect();
          return {
            beforeHtml: window.__b033BeforeHtml,
            pubRect: { x: pubRect.left, y: pubRect.top, width: pubRect.width, height: pubRect.height },
            secRect: { x: secRect.left, y: secRect.top, width: secRect.width, height: secRect.height },
          };
        })()`,
      },
    });
    expect(setup.outcome.kind).toBe("ok");
    if (setup.outcome.kind !== "ok") return;
    const { beforeHtml, pubRect, secRect } = (setup.outcome.value as {
      result: {
        beforeHtml: string;
        pubRect: { x: number; y: number; width: number; height: number };
        secRect: { x: number; y: number; width: number; height: number };
      };
    }).result;

    const shot = await manager.handleTabRequest({
      id: "b033-shot",
      threadKey,
      request: { op: "screenshot", tabRef },
    });
    expect(shot.outcome.kind).toBe("ok");
    if (shot.outcome.kind !== "ok") return;
    const png = Buffer.from((shot.outcome.value as { base64: string }).base64, "base64");
    const decoded = decodePngPixels(png);
    expect(countBrightRedPixels(decoded, pubRect)).toBeGreaterThan(20);
    expect(countBrightRedPixels(decoded, secRect)).toBe(0);

    const verify = await manager.handleTabRequest({
      id: "b033-verify",
      threadKey,
      request: {
        op: "evaluate",
        tabRef,
        expression: `(() => {
          const pending = window.__b033Mo.takeRecords();
          window.__b033Mo.disconnect();
          return {
            afterHtml: document.getElementById("b033-editor").innerHTML,
            mutations: window.__b033BodyMutations + pending.length,
            adoptedSheets: document.adoptedStyleSheets.length,
          };
        })()`,
      },
    });
    expect(verify.outcome.kind).toBe("ok");
    if (verify.outcome.kind === "ok") {
      expect(verify.outcome.value).toEqual({
        result: {
          afterHtml: beforeHtml,
          mutations: 0,
          adoptedSheets: 0,
        },
      });
    }

    await manager.handleTabRequest({ id: "b033-close", threadKey, request: { op: "close", tabRef } });
  }, 30_000);

  it("P1-2 (real headless Chromium): top-layer <dialog>.showModal() password input is masked in both live_frame JPEG and screenshot PNG", async () => {
    if (!manager) throw new Error("TabManager not initialized");
    const threadKey = "goat2-local:p1-2-top-layer";
    const opened = await manager.handleTabRequest({
      id: "p12-open",
      threadKey,
      request: { op: "open", url: `${baseUrl}/redact` },
    });
    expect(opened.outcome.kind).toBe("ok");
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    if (!tabRef) return;

    const setup = await manager.handleTabRequest({
      id: "p12-setup",
      threadKey,
      request: {
        op: "evaluate",
        tabRef,
        expression: `(() => {
          const dlg = document.createElement("dialog");
          dlg.id = "p12-modal";
          dlg.style.cssText = "padding:16px;background:#ffffff;border:2px solid #000000;";
          const inp = document.createElement("input");
          inp.id = "p12-modal-pw";
          inp.type = "password";
          inp.value = "TOP_LAYER_MODAL_SECRET";
          inp.style.cssText = "width:360px;height:48px;font-size:28px;font-weight:900;color:#ff0000;background:#ffffff;border:0;";
          dlg.appendChild(inp);
          document.body.appendChild(dlg);
          dlg.showModal();
          const r = inp.getBoundingClientRect();
          return {
            modalRect: { x: r.left, y: r.top, width: r.width, height: r.height },
            vw: window.innerWidth,
            vh: window.innerHeight,
          };
        })()`,
      },
    });
    expect(setup.outcome.kind).toBe("ok");
    if (setup.outcome.kind !== "ok") return;
    const { modalRect, vw, vh } = (setup.outcome.value as {
      result: { modalRect: { x: number; y: number; width: number; height: number }; vw: number; vh: number };
    }).result;

    // 1) Host PNG screenshot masks the top-layer modal password with zero red pixels.
    const pngShot = await manager.handleTabRequest({
      id: "p12-png",
      threadKey,
      request: { op: "screenshot", tabRef },
    });
    expect(pngShot.outcome.kind).toBe("ok");
    if (pngShot.outcome.kind === "ok") {
      const png = Buffer.from((pngShot.outcome.value as { base64: string }).base64, "base64");
      expect(countBrightRedPixels(decodePngPixels(png), modalRect)).toBe(0);
    }

    // 2) Live JPEG frame uses popover="manual" + showPopover() top-layer overlay:
    //    verify zero leaked bright-red pixels inside the modal password box on the decoded JPEG!
    const liveShot = await manager.handleTabRequest({
      id: "p12-live",
      threadKey,
      request: { op: "live_frame", tabRef, maxWidth: Math.min(960, vw), quality: 90 },
    });
    expect(liveShot.outcome.kind).toBe("ok");
    if (liveShot.outcome.kind === "ok") {
      const val = liveShot.outcome.value as { base64: string; width: number; height: number };
      const checkJpeg = await manager.handleTabRequest({
        id: "p12-decode-jpeg",
        threadKey,
        request: {
          op: "evaluate",
          tabRef,
          expression: `(async () => {
            const img = new Image();
            await new Promise((resolve, reject) => {
              img.onload = resolve;
              img.onerror = reject;
              img.src = "data:image/jpeg;base64," + ${JSON.stringify(val.base64)};
            });
            const c = document.createElement("canvas");
            c.width = img.width;
            c.height = img.height;
            const ctx = c.getContext("2d");
            ctx.drawImage(img, 0, 0);
            const sx = img.width / ${vw};
            const sy = img.height / ${vh};
            const x0 = Math.max(0, Math.floor(${modalRect.x} * sx) + 2);
            const y0 = Math.max(0, Math.floor(${modalRect.y} * sy) + 2);
            const w = Math.max(1, Math.floor(${modalRect.width} * sx) - 4);
            const h = Math.max(1, Math.floor(${modalRect.height} * sy) - 4);
            const data = ctx.getImageData(x0, y0, w, h).data;
            let redCount = 0;
            for (let i = 0; i < data.length; i += 4) {
              if (data[i] > 180 && data[i + 1] < 80 && data[i + 2] < 80) redCount += 1;
            }
            return { redCount, width: img.width, height: img.height };
          })()`,
        },
      });
      expect(checkJpeg.outcome.kind).toBe("ok");
      if (checkJpeg.outcome.kind === "ok") {
        expect((checkJpeg.outcome.value as { result: { redCount: number } }).result.redCount).toBe(0);
      }
    }

    // 3) Mid-session popover opened AFTER initial live_frame capture (R2 P1-2 lifecycle):
    //    open a [popover] with a bright-red password input and verify 0 leaked red pixels in live_frame JPEG!
    const popRectRes = await manager.handleTabRequest({
      id: "p12-open-pop",
      threadKey,
      request: {
        op: "evaluate",
        tabRef,
        expression: `(() => {
          const prevDlg = document.getElementById("p12-modal");
          if (prevDlg && typeof prevDlg.close === "function") prevDlg.close();
          const pop = document.createElement("div");
          pop.id = "late-pop";
          pop.setAttribute("popover", "manual");
          pop.style.cssText = "position:fixed;left:120px;top:120px;padding:12px;background:#fff;border:0;";
          const inp = document.createElement("input");
          inp.type = "password";
          inp.value = "LatePopoverSecret999";
          inp.style.cssText = "width:240px;height:44px;background:#ff0000;color:#ff0000;border:0;outline:0;";
          pop.appendChild(inp);
          document.body.appendChild(pop);
          pop.showPopover();
          const r = inp.getBoundingClientRect();
          return { x: Math.round(r.left), y: Math.round(r.top), width: Math.round(r.width), height: Math.round(r.height) };
        })()`,
      },
    });
    expect(popRectRes.outcome.kind).toBe("ok");
    const popRect = (popRectRes.outcome as { kind: "ok"; value: { result: { x: number; y: number; width: number; height: number } } }).value.result;
    const livePopShot = await manager.handleTabRequest({
      id: "p12-live-pop",
      threadKey,
      request: { op: "live_frame", tabRef, maxWidth: Math.min(960, vw), quality: 90 },
    });
    expect(livePopShot.outcome.kind).toBe("ok");
    if (livePopShot.outcome.kind === "ok") {
      const val = livePopShot.outcome.value as { base64: string; width: number; height: number };
      const checkPopJpeg = await manager.handleTabRequest({
        id: "p12-decode-pop-jpeg",
        threadKey,
        request: {
          op: "evaluate",
          tabRef,
          expression: `(async () => {
            const img = new Image();
            await new Promise((resolve, reject) => {
              img.onload = resolve;
              img.onerror = reject;
              img.src = "data:image/jpeg;base64," + ${JSON.stringify(val.base64)};
            });
            const c = document.createElement("canvas");
            c.width = img.width;
            c.height = img.height;
            const ctx = c.getContext("2d");
            ctx.drawImage(img, 0, 0);
            const sx = img.width / ${vw};
            const sy = img.height / ${vh};
            const x0 = Math.max(0, Math.floor(${popRect.x} * sx) + 2);
            const y0 = Math.max(0, Math.floor(${popRect.y} * sy) + 2);
            const w = Math.max(1, Math.floor(${popRect.width} * sx) - 4);
            const h = Math.max(1, Math.floor(${popRect.height} * sy) - 4);
            const data = ctx.getImageData(x0, y0, w, h).data;
            let redCount = 0;
            for (let i = 0; i < data.length; i += 4) {
              if (data[i] > 180 && data[i + 1] < 80 && data[i + 2] < 80) redCount += 1;
            }
            return { redCount };
          })()`,
        },
      });
      expect(checkPopJpeg.outcome.kind).toBe("ok");
      if (checkPopJpeg.outcome.kind === "ok") {
        expect((checkPopJpeg.outcome.value as { result: { redCount: number } }).result.redCount).toBe(0);
      }
    }

    await manager.handleTabRequest({ id: "p12-close", threadKey, request: { op: "close", tabRef } });
  }, 30_000);
});
