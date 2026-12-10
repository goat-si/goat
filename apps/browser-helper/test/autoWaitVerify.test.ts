// Real headless Chromium: in-page waitFor on any element and split inline text, load-state aliases, and single-hop
// action verification (confirmed with evidence, unverifiable on a no-op).
import * as NodeHttp from "node:http";
import type { AddressInfo } from "node:net";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { discoverBrowserExecutable } from "../src/browserDiscovery.ts";
import type { AgentTabRef, ScreenTabOutcome } from "../src/observation.ts";
import { TabManager } from "../src/tabManager.ts";

const PAGE = `<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Auto Wait Fixture</title></head>
<body>
  <div data-testid="panel" class="panel">Ready panel</div>
  <nav><span>Terminals</span> (1)</nav>
  <div id="later-slot"></div>
  <button id="toggle" type="button">Toggle</button>
  <div id="status"></div>
  <input id="field" type="text" />
  <div id="inert">Inert text</div>
  <div contenteditable="true" style="-webkit-text-security: disc">hunter2-masked-credential</div>
  <p>Session: tok3n-abcdef123456</p>
  <span class="twin" style="display: none">Twin</span><span class="twin">Twin</span>
  <button id="plain" type="button">Plain</button>
  <input id="ticker" type="text" />
  <div style="margin-top: 3000px">Far below the fold</div>
  <script>
    document.getElementById("toggle").addEventListener("click", function () {
      var modal = document.createElement("div");
      modal.className = "modal";
      modal.textContent = "Opened";
      document.getElementById("status").appendChild(modal);
    });
    // An unrelated widget keeps firing input events on its own field.
    // discipline-allow: test-fixed-sleep the fixture page's own ticker; nothing in the test reads state after a sleep
    setInterval(function () { document.getElementById("ticker").dispatchEvent(new Event("input", { bubbles: true })); }, 5);
    // discipline-allow: test-fixed-sleep the fixture page itself inserts an element later; the test waits on it with waitFor
    setTimeout(function () {
      var late = document.createElement("section");
      late.setAttribute("data-testid", "late");
      late.textContent = "Late section";
      document.getElementById("later-slot").appendChild(late);
    }, 300);
  </script>
</body>
</html>`;

const browserAvailable = discoverBrowserExecutable().available;

function verification(outcome: ScreenTabOutcome): { verdict: string; evidence: string[] } | undefined {
  if (outcome.kind !== "ok" || outcome.value === null || typeof outcome.value !== "object") return undefined;
  return (outcome.value as { _verification?: { verdict: string; evidence: string[] } })._verification;
}

describe.skipIf(!browserAvailable)("headless in-page waitFor and action witness", () => {
  let server: NodeHttp.Server | null = null;
  let baseUrl = "";
  let manager: TabManager | null = null;
  let tabRef: AgentTabRef | undefined;
  let openedOutcome: ScreenTabOutcome | undefined;
  const threadKey = "goat2-local:auto-wait-thread";
  let seq = 0;
  const call = async (request: Record<string, unknown>) => {
    if (!manager || !tabRef) throw new Error("no tab");
    seq += 1;
    return (await manager.handleTabRequest({ id: `aw-${seq}`, threadKey, request: { ...request, tabRef } })).outcome;
  };
  const timed = async (request: Record<string, unknown>) => {
    const started = performance.now();
    const outcome = await call(request);
    return { outcome, ms: performance.now() - started };
  };

  beforeAll(async () => {
    server = NodeHttp.createServer((req, res) => {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8", "set-cookie": "session=tok3n-abcdef123456; Path=/" });
      res.end(req.url === "/second" ? "<!doctype html><title>Second</title><p>Second page</p>" : PAGE);
    });
    await new Promise<void>((resolve) => server?.listen(0, "127.0.0.1", () => resolve()));
    baseUrl = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    manager = new TabManager({ sweepIntervalMs: 0 });
    const opened = await manager.handleTabRequest({ id: "aw-open", threadKey, request: { op: "open", url: `${baseUrl}/` } });
    expect(opened.outcome.kind).toBe("ok");
    tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    openedOutcome = opened.outcome;
    // Warm the isolated world once, as the first observe of a session does.
    expect((await call({ op: "observe" })).kind).toBe("ok");
  }, 30_000);

  afterAll(async () => {
    await manager?.shutdown();
    await new Promise<void>((resolve) => (server ? server.close(() => resolve()) : resolve()));
  }, 30_000);

  it("confirms openTab", () => {
    expect(openedOutcome && verification(openedOutcome)).toEqual({ verdict: "confirmed", evidence: ["observed:tab_opened"] });
  });

  it("resolves a generic [data-testid] div and split inline text in under 50 ms", async () => {
    const panel = await timed({ op: "wait_for", condition: { target: { kind: "selector", selector: '[data-testid="panel"]' } }, timeoutMs: 2000 });
    expect(panel.outcome).toMatchObject({ kind: "ok", value: { status: "met", met: true } });
    expect(panel.ms).toBeLessThan(50);

    const split = await timed({ op: "wait_for", condition: { text: "Terminals (1)" }, timeoutMs: 2000 });
    expect(split.outcome).toMatchObject({ kind: "ok", value: { status: "met", met: true } });
    expect(split.ms).toBeLessThan(50);

    const below = await timed({ op: "wait_for", condition: { text: "Far below the fold" }, timeoutMs: 2000 });
    expect(below.outcome).toMatchObject({ kind: "ok", value: { status: "met", met: true } });
    expect(below.ms).toBeLessThan(50);

    const visibleDiv = await timed({ op: "wait_for", condition: { target: { kind: "selector", selector: "div.panel" }, state: "visible" }, timeoutMs: 2000 });
    expect(visibleDiv.outcome).toMatchObject({ kind: "ok", value: { status: "met" } });
    expect(visibleDiv.ms).toBeLessThan(50);
  });

  it("waits for an element that appears later and reports diagnostics on timeout", async () => {
    const late = await call({ op: "wait_for", condition: { target: { kind: "selector", selector: 'section[data-testid="late"]' } }, timeoutMs: 3000 });
    expect(late).toMatchObject({ kind: "ok", value: { status: "met", met: true } });

    const missing = await timed({ op: "wait_for", condition: { target: { kind: "selector", selector: "#does-not-exist" } }, timeoutMs: 150 });
    expect(missing.outcome).toMatchObject({ kind: "ok", value: { status: "timeout", met: false, reason: "selector_not_found", selectorMatched: false } });
    const elapsed = missing.outcome.kind === "ok" ? (missing.outcome.value as { elapsedMs: number }).elapsedMs : 0;
    expect(elapsed).toBeGreaterThanOrEqual(140);
    expect(missing.ms).toBeLessThan(1000);
  });

  it("never answers a text wait from masked text or a known secret, and refuses value-attribute selectors", async () => {
    const masked = await call({ op: "wait_for", condition: { text: "hunter2-masked" }, timeoutMs: 150 });
    expect(masked).toMatchObject({ kind: "ok", value: { status: "timeout", met: false } });
    // The cookie value shown on the page is masked by observe(), so a guess at it is never met.
    const cookieGuess = await call({ op: "wait_for", condition: { text: "tok3n-abcdef" }, timeoutMs: 150 });
    expect(cookieGuess).toMatchObject({ kind: "ok", value: { status: "timeout", met: false } });
    const shortGuess = await call({ op: "wait_for", condition: { text: "tok" }, timeoutMs: 150 });
    expect(shortGuess).toMatchObject({ kind: "ok", value: { status: "timeout", met: false } });
    for (const selector of ['input[value^="a"]', '[data-token^="t"]', '[title*="x"]', 'input[\\76 alue="a"]', 'input[value]']) {
      const refusedWait = await call({ op: "wait_for", condition: { target: { kind: "selector", selector } }, timeoutMs: 150 });
      expect(refusedWait, selector).toEqual({ kind: "refused", reason: "params_not_allowed" });
    }
  });

  it("checks once at timeoutMs 0 and matches any element of a selector", async () => {
    const zero = await call({ op: "wait_for", condition: { target: { kind: "selector", selector: '[data-testid="panel"]' } }, timeoutMs: 0 });
    expect(zero).toMatchObject({ kind: "ok", value: { status: "met", met: true } });
    const twin = await call({ op: "wait_for", condition: { target: { kind: "selector", selector: ".twin" }, state: "visible" }, timeoutMs: 500 });
    expect(twin).toMatchObject({ kind: "ok", value: { status: "met", met: true } });
  });

  it("accepts the load, domContentLoaded and networkIdle load states", async () => {
    for (const loadState of ["load", "domContentLoaded", "networkIdle"]) {
      const res = await call({ op: "wait_for", condition: { loadState }, timeoutMs: 1000 });
      expect(res).toMatchObject({ kind: "ok", value: { status: "met", met: true, navPhase: "loaded" } });
      expect(await call({ op: "verify_state", condition: { loadState } })).toMatchObject({ kind: "ok", value: { met: true } });
    }
  });

  it("confirms a CSS-selector click that mutates a sibling, typing and navigation, and stays unverifiable on a no-op", async () => {
    // Let the page go quiet after its own late insert, so a mutation can only come from the click.
    // discipline-allow: test-fixed-sleep the page must stay quiet for the witness quiet window (200 ms) before the click; nothing is read back after a sleep
    await new Promise((resolve) => setTimeout(resolve, 300));
    const clicked = await call({ op: "click", target: { kind: "selector", selector: "#toggle" } });
    expect(verification(clicked)?.verdict).toBe("confirmed");
    expect(verification(clicked)?.evidence).toContain("observed:dom_mutated");

    const noop = await call({ op: "click", target: { kind: "selector", selector: "#inert" } });
    expect(noop.kind).toBe("ok");
    expect(verification(noop)).toBeUndefined();

    const typed = await call({ op: "type_text", target: { kind: "selector", selector: "#field" }, text: "abc" });
    // The field got focus during the action; its value now differs from its value when focus arrived.
    expect(verification(typed)?.evidence).toEqual(["observed:value_changed"]);
    const typedMore = await call({ op: "type_text", text: "def" });
    expect(verification(typedMore)?.evidence).toEqual(["observed:value_changed"]);

    const pressed = await call({ op: "press_key", key: "ArrowLeft" });
    expect(verification(pressed)?.evidence).toContain("observed:value_changed");

    // Typing into a button lands nothing; the ticker's input events elsewhere do not confirm it.
    const focusPlain = await call({ op: "click", target: { kind: "selector", selector: "#plain" } });
    expect(focusPlain.kind).toBe("ok");
    const typedNowhere = await call({ op: "type_text", text: "zzz" });
    expect(typedNowhere.kind).toBe("ok");
    expect(verification(typedNowhere)).toBeUndefined();

    const navigated = await call({ op: "navigate", url: `${baseUrl}/second` });
    expect(verification(navigated)?.evidence).toEqual(expect.arrayContaining(["observed:url_changed", "observed:navigation"]));
  });
});
