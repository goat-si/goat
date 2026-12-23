// Real headless Chrome under the Desktop browser code path (ScreenTabOps -> AutomationActions -> AutomationPageWitness
// -> CDP): waitFor resolves generic elements and split inline text inside the page without observe(), and CSS-selector
// clicks, typing and key presses come back confirmed in one hop while a no-op stays unverifiable.
// Skipped when no Chrome or Chromium is installed (set GOAT2_TEST_CHROME to point at one).
import assert from "node:assert/strict";
import { spawn, type ChildProcess } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import * as NodeHttp from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, it } from "node:test";
import { createAutomationActions, type ActionContext } from "../preview/automation/AutomationActions.ts";
import { createAutomationDomHelpers, type LiveSession } from "../preview/automation/AutomationDomHelpers.ts";
import type { AgentTabRef, AutomationPort, AutomationRefusal, CdpLease } from "../preview/automation/AutomationPort.ts";
import { cleanHostTestEnv } from "../test-fixtures/cleanTestEnv.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";
import type { ScreenTabOutcome } from "./ScreenTabVerify.ts";

const PAGE = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>Desktop Auto Wait</title></head>
<body>
  <div data-testid="panel" class="panel">Ready panel</div>
  <nav><span>Terminals</span> (1)</nav>
  <div id="later-slot"></div>
  <button id="toggle" type="button" style="width:120px;height:40px">Toggle</button>
  <div id="status"></div>
  <input id="field" type="text" style="width:200px" />
  <div id="inert" style="width:200px;height:40px">Inert text</div>
  <div contenteditable="true" style="-webkit-text-security: disc">hunter2-masked-credential</div>
  <p>Session: tok3n-abcdef123456</p>
  <style>
    .row { position: relative; display: block; width: 200px; height: 40px; }
    .row input { position: absolute; left: 92px; top: 12px; width: 16px; height: 16px; margin: 0; }
    .row .art { position: absolute; inset: 0; background: #ccc; }
  </style>
  <label class="row"><input type="checkbox" id="inside"><span class="art">Inside</span></label>
  <div class="row"><input type="radio" id="beside"><label class="art" for="beside">Beside</label></div>
  <label class="row"><input type="checkbox" id="linked"><a class="art" href="#terms">Terms</a></label>
  <label class="row"><input type="checkbox" id="off" disabled><span class="art">Off</span></label>
  <div class="row"><input type="checkbox" id="foreign"><label class="art" for="inside">Other control</label></div>
  <div class="row"><button id="quiet" type="button" class="art">Quiet</button><div id="cover" class="art">Loading</div></div>
  <script>
    document.getElementById("toggle").addEventListener("click", function () {
      var modal = document.createElement("div");
      modal.className = "modal";
      modal.textContent = "Opened";
      document.getElementById("status").appendChild(modal);
    });
    // discipline-allow: test-fixed-sleep the fixture page itself inserts an element later; the test waits on it with waitFor
    setTimeout(function () {
      var late = document.createElement("section");
      late.setAttribute("data-testid", "late");
      late.textContent = "Late section";
      document.getElementById("later-slot").appendChild(late);
    }, 300);
  </script>
</body></html>`;

const CHROME = [
  process.env["GOAT2_TEST_CHROME"],
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/Applications/Chromium.app/Contents/MacOS/Chromium",
  "/usr/bin/google-chrome",
  "/usr/bin/chromium",
  "/usr/bin/chromium-browser",
].find((path): path is string => typeof path === "string" && path.length > 0 && existsSync(path));

const REF: AgentTabRef = { threadId: "env:thread", tabId: "tab-1", generation: 1 };

class Cdp {
  private nextId = 0;
  private readonly pending = new Map<number, { resolve: (v: unknown) => void; reject: (e: Error) => void }>();
  private readonly ws: WebSocket;
  constructor(ws: WebSocket) {
    this.ws = ws;
    ws.addEventListener("message", (event) => {
      const msg = JSON.parse(String(event.data)) as { id?: number; result?: unknown; error?: { message?: string } };
      const waiter = msg.id === undefined ? undefined : this.pending.get(msg.id);
      if (!waiter || msg.id === undefined) return;
      this.pending.delete(msg.id);
      if (msg.error) waiter.reject(new Error(msg.error.message ?? "cdp error"));
      else waiter.resolve(msg.result ?? {});
    });
  }
  static async connect(url: string): Promise<Cdp> {
    const ws = new WebSocket(url);
    await new Promise<void>((resolve, reject) => {
      ws.addEventListener("open", () => resolve(), { once: true });
      ws.addEventListener("error", () => reject(new Error("websocket error")), { once: true });
    });
    return new Cdp(ws);
  }
  send(method: string, params: Record<string, unknown> = {}): Promise<unknown> {
    this.nextId += 1;
    const id = this.nextId;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }
  close(): void {
    this.ws.close();
  }
}

async function launchChrome(dir: string): Promise<{ child: ChildProcess; browserWs: string }> {
  const executable = CHROME as string;
  const child = spawn(
    executable,
    ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${dir}`, "--no-first-run", "--no-default-browser-check", "--disable-gpu", "--disable-extensions", "about:blank"],
    { stdio: ["ignore", "ignore", "pipe"], env: cleanHostTestEnv() },
  );
  // The child proves it started with its DevTools line before anything is timed.
  const browserWs = await new Promise<string>((resolve, reject) => {
    let buffered = "";
    // discipline-allow: test-fixed-sleep upper bound on Chrome printing its ready line; the child proves it started before anything is timed
    const timer = setTimeout(() => reject(new Error("Chrome did not print its DevTools endpoint in 20s")), 20_000);
    child.stderr?.on("data", (chunk: Buffer) => {
      buffered += chunk.toString("utf8");
      const match = /DevTools listening on (ws:\/\/\S+)/.exec(buffered);
      if (match?.[1]) {
        clearTimeout(timer);
        resolve(match[1]);
      }
    });
    child.once("exit", () => reject(new Error("Chrome exited before it was ready")));
  });
  return { child, browserWs };
}

describe("Desktop browser path on real Chrome: in-page waitFor and single-hop verification", { skip: CHROME === undefined ? "no Chrome or Chromium installed" : false }, () => {
  let dir = "";
  let chrome: ChildProcess | null = null;
  let server: NodeHttp.Server | null = null;
  let cdp: Cdp | null = null;
  let port: AutomationPort;
  let observes = 0;
  let pageUrl = "";
  let seq = 0;

  const run = async (op: string, request: Record<string, unknown>): Promise<ScreenTabOutcome> => {
    seq += 1;
    const now = () => performance.now();
    return serveExtendedTabOp({ port, op, id: `0123456789abcdef0123456789abcdef.t:${seq}`, tabRef: REF, request: { op, ...request }, deadline: now() + 10_000, now, maxReplyBytes: 1_000_000 });
  };
  const verdict = (outcome: ScreenTabOutcome) =>
    outcome.kind === "ok" && outcome.value !== null && typeof outcome.value === "object"
      ? (outcome.value as { _verification?: { verdict: string; evidence: string[] } })._verification
      : undefined;
  const timedWait = async (condition: Record<string, unknown>, timeoutMs = 2000) => {
    const started = performance.now();
    const outcome = await run("wait_for", { condition, timeoutMs });
    return { outcome, ms: performance.now() - started };
  };

  before(async () => {
    dir = await mkdtemp(join(tmpdir(), "goat2-desktop-witness-"));
    server = NodeHttp.createServer((_req, res) => {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end(PAGE);
    });
    await new Promise<void>((resolve) => server?.listen(0, "127.0.0.1", () => resolve()));
    pageUrl = `http://127.0.0.1:${(server.address() as AddressInfo).port}/`;
    const launched = await launchChrome(dir);
    chrome = launched.child;
    const httpBase = launched.browserWs.replace(/^ws:\/\//, "http://").replace(/\/devtools\/browser\/.*$/, "");
    const targets = (await (await fetch(`${httpBase}/json/list`)).json()) as Array<{ type: string; webSocketDebuggerUrl: string }>;
    const page = targets.find((target) => target.type === "page");
    assert.ok(page, "Chrome has a page target");
    cdp = await Cdp.connect(page.webSocketDebuggerUrl);
    const client = cdp;
    await client.send("Page.navigate", { url: pageUrl });
    for (let i = 0; i < 100; i += 1) {
      const ready = (await client.send("Runtime.evaluate", { expression: "document.readyState", returnByValue: true })) as { result?: { value?: string } };
      if (ready.result?.value === "complete") break;
      // discipline-allow: test-fixed-sleep bounded readyState poll (up to 2 s), the condition is read each round
      await new Promise((resolve) => setTimeout(resolve, 20));
    }

    const session: LiveSession = { isDestroyed: () => false, isDevToolsOpened: () => false, send: (method, params) => client.send(method, params ?? {}) };
    const sessionFor = async () => session;
    const dom = createAutomationDomHelpers(sessionFor);
    const runner = await import("../preview/automation/AutomationPageWitness.ts").then((mod) => mod.createInPageRunner(sessionFor)).catch(() => null);
    const tabRecord = { url: pageUrl, surfaceGeneration: 1, threadKey: "env:thread", tabId: REF.tabId, generation: 1, controller: "agent", closed: false, kept: false };
    const ctx = {
      threadKey: "env:thread",
      tabs: {
        ...(runner ? { runInPage: runner.runInPage } : {}),
        probeElementState: dom.probeElementState,
        probeClickTarget: dom.probeClickTarget,
        hasOpenDialog: () => false,
        readCookies: async () => [{ name: "session", value: "tok3n-abcdef123456" }],
      },
      fence: { isFenced: async () => false },
      sessions: { knownValues: () => [] },
      live: () => ({ tab: tabRecord, state: { navStatus: { kind: "Idle" } } }),
    } as unknown as ActionContext;
    const actions = createAutomationActions(ctx);
    const lease: CdpLease = {
      leaseId: "lease-1",
      ref: REF,
      async send(method, params = {}, requestId) {
        try {
          const result = (await client.send(method, params)) as Record<string, never>;
          return { result, ...(requestId ? { receipt: { kind: "dispatched" as const, requestId, ref: REF, at: Date.now() } } : {}) };
        } catch {
          return { kind: "refused", reason: "unavailable" } as AutomationRefusal;
        }
      },
      end() {},
    };
    port = {
      ...actions,
      cdp: async () => lease,
      tabStatus: async () => ({ tabId: REF.tabId, url: pageUrl, title: "Desktop Auto Wait", loading: false, canGoBack: false, canGoForward: false, controller: "agent", navPhase: "loaded", surfaceGeneration: 1, kept: false }),
      querySelector: async (_ref: AgentTabRef, selector: string) => {
        const found = await dom.querySelector(REF.tabId, selector);
        return found !== null && typeof found === "object" ? found : ({ kind: "refused", reason: "unavailable" } as AutomationRefusal);
      },
      observe: async () => {
        observes += 1;
        return { elements: [], frames: [], title: "Desktop Auto Wait", url: pageUrl, surfaceGeneration: 1 };
      },
    } as unknown as AutomationPort;
  });

  after(async () => {
    cdp?.close();
    if (chrome && chrome.exitCode === null) {
      const exited = new Promise((resolve) => chrome?.once("exit", resolve));
      chrome.kill("SIGTERM");
      // discipline-allow: test-fixed-sleep escalates to SIGKILL only if Chrome ignores SIGTERM, so every child is reaped
      const timer = setTimeout(() => chrome?.kill("SIGKILL"), 5_000);
      await exited;
      clearTimeout(timer);
    }
    await new Promise<void>((resolve) => (server ? server.close(() => resolve()) : resolve()));
    if (dir) await rm(dir, { recursive: true, force: true });
  });

  it("waitFor resolves a generic [data-testid] div and split inline text in under 50 ms without observe()", async () => {
    // One untimed wait creates the isolated world, as the first read of a session does.
    await timedWait({ target: { kind: "selector", selector: "body" } });
    observes = 0;
    const panel = await timedWait({ target: { kind: "selector", selector: '[data-testid="panel"]' } });
    assert.equal(panel.outcome.kind, "ok");
    assert.equal((panel.outcome as { value: { status: string } }).value.status, "met");
    assert.ok(panel.ms < 50, `generic div wait took ${panel.ms.toFixed(1)} ms`);

    const split = await timedWait({ text: "Terminals (1)" });
    assert.equal((split.outcome as { value: { status: string } }).value.status, "met");
    assert.ok(split.ms < 50, `split text wait took ${split.ms.toFixed(1)} ms`);
    assert.equal(observes, 0);
  });

  it("waitFor resolves an element that appears later, and a missing one times out with diagnostics", async () => {
    const late = await timedWait({ target: { kind: "selector", selector: 'section[data-testid="late"]' } }, 3000);
    assert.equal((late.outcome as { value: { status: string } }).value.status, "met");
    const missing = await timedWait({ target: { kind: "selector", selector: "#does-not-exist" } }, 150);
    assert.deepEqual(
      { ...(missing.outcome as { value: Record<string, unknown> }).value, elapsedMs: 0 },
      { status: "timeout", met: false, url: pageUrl, title: "Desktop Auto Wait", navPhase: "loaded", elapsedMs: 0, reason: "selector_not_found", selectorMatched: false },
    );
  });

  it("never answers a text wait from masked text or a known secret, and refuses value-attribute selectors", async () => {
    const masked = await timedWait({ text: "hunter2-masked" }, 150);
    assert.equal((masked.outcome as { value: { status: string } }).value.status, "timeout");
    observes = 0;
    const guess = await timedWait({ text: "tok3n-abcdef" }, 150);
    assert.equal((guess.outcome as { value: { status: string } }).value.status, "timeout");
    assert.ok(observes > 0, "a secret-overlapping text wait goes to the masked observe() path");
    const shortGuess = await timedWait({ text: "tok" }, 150);
    assert.equal((shortGuess.outcome as { value: { status: string } }).value.status, "timeout");
    for (const selector of ['input[value^="a"]', '[data-token^="t"]', '[title*="x"]', 'input[\\76 alue="a"]', 'input[value]']) {
      const refusedWait = await run("wait_for", { condition: { target: { kind: "selector", selector } }, timeoutMs: 150 });
      assert.deepEqual(refusedWait, { kind: "refused", reason: "params_not_allowed" }, selector);
    }
  });

  it("confirms a CSS-selector click that adds a sibling, typing and a key press, and stays unverifiable on a no-op", async () => {
    // The page is quiet after its own late insert, and the earlier waits installed the witness.
    // discipline-allow: test-fixed-sleep the page must stay quiet for the witness quiet window (200 ms) before the click; nothing is read back after a sleep
    await new Promise((resolve) => setTimeout(resolve, 300));
    const clicked = await run("click", { target: { kind: "selector", selector: "#toggle" } });
    assert.equal(verdict(clicked)?.verdict, "confirmed");
    assert.ok(verdict(clicked)?.evidence.includes("observed:dom_mutated"), JSON.stringify(verdict(clicked)));

    const noop = await run("click", { target: { kind: "selector", selector: "#inert" } });
    assert.equal(noop.kind, "ok");
    assert.equal(verdict(noop), undefined);

    const typed = await run("type_text", { target: { kind: "selector", selector: "#field" }, text: "abc" });
    assert.equal(verdict(typed)?.verdict, "confirmed");
    assert.ok(verdict(typed)?.evidence.includes("observed:value_changed"), JSON.stringify(verdict(typed)));

    const pressed = await run("press_key", { key: "ArrowLeft" });
    assert.equal(verdict(pressed)?.verdict, "confirmed");
    assert.ok(verdict(pressed)?.evidence.includes("observed:value_changed"), JSON.stringify(verdict(pressed)));
  });

  const isChecked = async (id: string) => {
    const reply = (await cdp?.send("Runtime.evaluate", { expression: `document.getElementById("${id}").checked`, returnByValue: true })) as { result?: { value?: boolean } };
    return reply.result?.value;
  };

  it("clicks a checkbox and a radio through their own label, and refuses every other cover", async () => {
    for (const id of ["inside", "beside"]) {
      const target = { kind: "selector", selector: `#${id}` };
      assert.deepEqual(await run("click", { target, button: "right" }), { kind: "refused", reason: "occluded" }, `${id}: a label passes on no right click`);
      assert.equal(await isChecked(id), false);
      assert.equal((await run("click", { target })).kind, "ok", id);
      assert.equal(await isChecked(id), true, id);
    }
    // A link inside the label, a disabled control and another control's label would not toggle the target.
    for (const id of ["linked", "off", "foreign"]) {
      assert.deepEqual(await run("click", { target: { kind: "selector", selector: `#${id}` } }), { kind: "refused", reason: "occluded" }, id);
      assert.equal(await isChecked(id), false, id);
    }
  });

  it("does not count a layer that went away before the click as the click's effect", async () => {
    // A wait installs the witness, and the 700 ms below outlast the page's own late insert, so the page is quiet when the click starts.
    await timedWait({ target: { kind: "selector", selector: "#quiet" } });
    // discipline-allow: test-fixed-sleep the page removes its own cover later; the click waits for that with timeoutMs
    await cdp?.send("Runtime.evaluate", { expression: `new Promise((r) => setTimeout(r, 700)).then(() => { setTimeout(() => document.getElementById("cover").remove(), 250); })`, awaitPromise: true });
    const clicked = await run("click", { target: { kind: "selector", selector: "#quiet" }, timeoutMs: 5_000 });
    assert.equal(clicked.kind, "ok", JSON.stringify(clicked));
    assert.ok(!(verdict(clicked)?.evidence ?? []).includes("observed:dom_mutated"), JSON.stringify(verdict(clicked)));
  });

  it("dom_settle answers settled on a quiet page, noisy on a busy one, and never passes its deadline", async () => {
    const settle = async (request: Record<string, unknown> = {}) => (await run("dom_settle", request)) as { kind: string; value: { status: string; settled: boolean; elapsedMs: number; mutations: number } };
    const quiet = await settle();
    assert.deepEqual([quiet.value.status, quiet.value.settled, quiet.value.mutations], ["settled", true, 0]);
    assert.ok(quiet.value.elapsedMs >= 80 && quiet.value.elapsedMs < 1_000, JSON.stringify(quiet));

    await cdp?.send("Runtime.evaluate", { expression: "window.tick = setInterval(() => { document.getElementById('status').textContent = String(Math.random()); }, 15); 0" });
    const noisy = await settle({ noisyCeilingMs: 200 });
    assert.deepEqual([noisy.value.status, noisy.value.settled], ["noisy", false]);
    assert.ok(noisy.value.mutations > 2 && noisy.value.elapsedMs >= 200 && noisy.value.elapsedMs < 1_500, JSON.stringify(noisy));

    const now = () => performance.now();
    const deadline = now() + 400;
    const cut = await serveExtendedTabOp({ port, op: "dom_settle", id: "0123456789abcdef0123456789abcdef.t:900", tabRef: REF, request: { op: "dom_settle", noisyCeilingMs: 5_000, timeoutMs: 10_000 }, deadline, now, maxReplyBytes: 65_536 });
    const answered = (cut as { value: { status: string; elapsedMs: number } }).value;
    assert.equal(answered.status, "timeout");
    // The answer names its own time, so a slow test machine cannot fail this.
    assert.ok(answered.elapsedMs <= 400, `answered after the deadline: ${answered.elapsedMs} ms`);
    await cdp?.send("Runtime.evaluate", { expression: "clearInterval(window.tick)" });

    for (const bad of [{ quietMs: 5 }, { quietMs: 700 }, { timeoutMs: 20_000 }, { noisyCeilingMs: "600" }]) {
      assert.deepEqual(await run("dom_settle", bad), { kind: "refused", reason: "params_not_allowed" }, JSON.stringify(bad));
    }
  });
});
