import assert from "node:assert/strict";
import * as NodeHttp from "node:http";
import type { AddressInfo } from "node:net";
import { describe, it } from "vitest";
import { discoverBrowserExecutable } from "../src/browserDiscovery.ts";
import { createGuardedPlaywrightContext } from "../src/contextEgressGuard.ts";
import { TabManager } from "../src/tabManager.ts";
import { createManager } from "./fakeBrowserFixture.ts";

describe("Wave E E-BR-SEC: browser-helper secret fill/fence, claim/unknown-effect latch, and race-free popup guard", () => {
  it("FA-P0-1: fill_secret/fill_login/fill_card enforce origin binding, evaluate taint, post-fill fence, and dynamic redaction", async () => {
    const { manager, harness } = createManager();
    const opened = await manager.handleTabRequest({
      id: "sec-open-1",
      threadKey: "env:t1",
      request: { op: "open", url: "https://vault.example/login" },
    });
    assert.equal(opened.outcome.kind, "ok");
    const ref = opened.outcome.tabRef;
    const page = harness.pages[0];
    assert.ok(ref && page);

    // 1. Origin mismatch refuses fail-closed before touching the DOM.
    const wrongOrigin = await manager.handleTabRequest({
      id: "sec-wrong-origin",
      threadKey: "env:t1",
      request: { op: "fill_secret", tabRef: ref, origin: "https://evil.example", value: "s3cr3t-tok-999" },
    });
    assert.deepEqual(wrongOrigin.outcome, { kind: "refused", reason: "origin_mismatch" });

    // 2. Pre-fill evaluate taints the document -> fill_secret refused redaction_refused until navigation.
    page.evaluateHook = async () => ({ ok: true, value: "ok" });
    const evalBefore = await manager.handleTabRequest({
      id: "sec-eval-taint",
      threadKey: "env:t1",
      request: { op: "evaluate", tabRef: ref, expression: "document.title" },
    });
    assert.equal(evalBefore.outcome.kind, "ok");

    const taintedFill = await manager.handleTabRequest({
      id: "sec-fill-tainted",
      threadKey: "env:t1",
      request: { op: "fill_secret", tabRef: ref, origin: "https://vault.example", value: "s3cr3t-tok-999" },
    });
    assert.deepEqual(taintedFill.outcome, { kind: "refused", reason: "redaction_refused" });

    // 3. Navigate to fresh document clears taint -> fill_login succeeds without echoing secret value.
    const nav = await manager.handleTabRequest({
      id: "sec-nav-fresh",
      threadKey: "env:t1",
      request: { op: "navigate", tabRef: ref, url: "https://vault.example/signin" },
    });
    assert.equal(nav.outcome.kind, "ok");

    page.evaluateHook = async () => ({ ok: true, value: { status: "ok", delivery: "complete", filledFields: ["username", "password"] } });
    const filled = await manager.handleTabRequest({
      id: "sec-fill-login",
      threadKey: "env:t1",
      request: {
        op: "fill_login",
        tabRef: ref,
        origin: "https://vault.example",
        credentials: { username: "alice@vault.example", password: "SuperSecretPassword!42" },
      },
    });
    assert.equal(filled.outcome.kind, "ok");
    const fillJson = JSON.stringify(filled.outcome);
    assert.equal(fillJson.includes("SuperSecretPassword!42"), false, "secret must never echo in fill response");
    assert.deepEqual(filled.outcome.value, { filled: true, delivery: "complete", filledFields: ["username", "password"] });

    // 4. Post-fill secret fence blocks evaluate, screenshot, and live_frame on the fenced document.
    const fencedEval = await manager.handleTabRequest({
      id: "sec-eval-fenced",
      threadKey: "env:t1",
      request: { op: "evaluate", tabRef: ref, expression: "1+1" },
    });
    assert.deepEqual(fencedEval.outcome, { kind: "refused", reason: "redaction_refused" });

    const fencedShot = await manager.handleTabRequest({
      id: "sec-shot-fenced",
      threadKey: "env:t1",
      request: { op: "screenshot", tabRef: ref },
    });
    assert.deepEqual(fencedShot.outcome, { kind: "refused", reason: "redaction_refused" });

    page.liveFrameHook = async () => ({ jpeg: Buffer.from([0xff, 0xd8, 0xff, 0xd9]), width: 720, height: 450 });
    const fencedFrame = await manager.handleTabRequest({
      id: "sec-frame-fenced",
      threadKey: "env:t1",
      request: { op: "live_frame", tabRef: ref },
    });
    assert.deepEqual(fencedFrame.outcome, { kind: "refused", reason: "redaction_refused" });

    // 4b. Same-document #hash jump & SPA pushState (framenavigated) MUST NOT clear the post-fill secret fence!
    await manager.handleTabRequest({
      id: "sec-nav-hash",
      threadKey: "env:t1",
      request: { op: "navigate", tabRef: ref, url: "https://vault.example/signin#done" },
    });
    page.emitNav("https://vault.example/spa-pushstate");
    assert.deepEqual(
      (await manager.handleTabRequest({ id: "sec-eval-after-hash", threadKey: "env:t1", request: { op: "evaluate", tabRef: ref, expression: "1+1" } })).outcome,
      { kind: "refused", reason: "redaction_refused" },
    );
    assert.deepEqual(
      (await manager.handleTabRequest({ id: "sec-shot-after-hash", threadKey: "env:t1", request: { op: "screenshot", tabRef: ref } })).outcome,
      { kind: "refused", reason: "redaction_refused" },
    );
    assert.deepEqual(
      (await manager.handleTabRequest({ id: "sec-frame-after-hash", threadKey: "env:t1", request: { op: "live_frame", tabRef: ref } })).outcome,
      { kind: "refused", reason: "redaction_refused" },
    );

    // 5. Navigating to a new page clears the document fence, while filled secret stays redacted in evaluate/logs/fetch!
    const navAfter = await manager.handleTabRequest({
      id: "sec-nav-after",
      threadKey: "env:t1",
      request: { op: "navigate", tabRef: ref, url: "https://vault.example/home" },
    });
    assert.equal(navAfter.outcome.kind, "ok");

    page.evaluateHook = async () => ({ ok: true, value: "leaked=SuperSecretPassword!42" });
    const postEval = await manager.handleTabRequest({
      id: "sec-eval-post-nav",
      threadKey: "env:t1",
      request: { op: "evaluate", tabRef: ref, expression: "document.body.innerText" },
    });
    assert.equal(postEval.outcome.kind, "ok");
    assert.equal(JSON.stringify(postEval.outcome).includes("SuperSecretPassword!42"), false, "filled secret must stay redacted across navigations");

    // 6. fill_card works on a fresh document and binds its fence to the document's loaderId (bfcache-safe).
    let liveLoaderId = "loader-home";
    const origSendCdp = page.sendCdp.bind(page);
    page.sendCdp = async (method, params) => {
      if (method === "Page.getFrameTree") return { frameTree: { frame: { loaderId: liveLoaderId } } };
      return origSendCdp(method, params);
    };
    const origGoto = page.goto.bind(page);
    page.goto = async (url: string) => {
      await origGoto(url);
      if (url.endsWith("/checkout")) liveLoaderId = "loader-checkout";
      else if (url.endsWith("/done")) liveLoaderId = "loader-done";
    };
    await manager.handleTabRequest({
      id: "sec-nav-checkout",
      threadKey: "env:t1",
      request: { op: "navigate", tabRef: ref, url: "https://vault.example/checkout" },
    });
    page.evaluateHook = async () => ({ ok: true, value: { status: "ok", delivery: "complete", filledFields: ["number", "cvc"] } });
    const cardFill = await manager.handleTabRequest({
      id: "sec-fill-card",
      threadKey: "env:t1",
      request: { op: "fill_card", tabRef: ref, origin: "https://vault.example", card: { number: "4111111111111111", cvc: "987" } },
    });
    assert.equal(cardFill.outcome.kind, "ok");
    assert.equal(JSON.stringify(cardFill.outcome).includes("4111111111111111"), false);

    // Navigate away (new loaderId clears docGeneration fence), then restore checkout via bfcache (old loaderId returns -> STILL fenced!).
    await manager.handleTabRequest({
      id: "sec-nav-done",
      threadKey: "env:t1",
      request: { op: "navigate", tabRef: ref, url: "https://vault.example/done" },
    });
    liveLoaderId = "loader-checkout";
    for (const [id, op] of [
      ["sec-card-bfcache-eval", "evaluate"],
      ["sec-card-bfcache-shot", "screenshot"],
      ["sec-card-bfcache-frame", "live_frame"],
    ] as const) {
      const req: Record<string, unknown> = op === "evaluate" ? { op, tabRef: ref, expression: "1" } : { op, tabRef: ref };
      assert.deepEqual(
        (await manager.handleTabRequest({ id, threadKey: "env:t1", request: req })).outcome,
        { kind: "refused", reason: "redaction_refused" },
        `fill_card bfcache restore must keep ${op} fenced via loaderId`,
      );
    }

    await manager.shutdown();
  });

  it("FA-P1-4: tracks real controller ownership across human takeover/release/claim and enforces unknown-effect latch", async () => {
    const { manager, harness } = createManager();
    const opened = await manager.handleTabRequest({
      id: "guard-open-1",
      threadKey: "env:t2",
      request: { op: "open", url: "https://app.example/" },
    });
    assert.equal(opened.outcome.kind, "ok");
    const ref = opened.outcome.tabRef;
    const page = harness.pages[0];
    assert.ok(ref && page);

    // 1. Human takeover flips list_tabs controller to "human".
    await manager.handleTabRequest({ id: "g-take", threadKey: "env:t2", request: { op: "human_take_control", tabRef: ref } });
    const listedHuman = await manager.handleTabRequest({ id: "g-list-h", threadKey: "env:t2", request: { op: "list_tabs" } });
    assert.equal(listedHuman.outcome.kind, "ok");
    const tabWhileHuman = (listedHuman.outcome.value as { tabs: Array<{ controller: string; surfaceGeneration: number }> }).tabs[0];
    assert.equal(tabWhileHuman?.controller, "human");

    // 2. Release human control leaves controller sticky as "human" until agent calls claim.
    await manager.handleTabRequest({ id: "g-rel", threadKey: "env:t2", request: { op: "human_release_control", tabRef: ref } });
    const statusAfterRel = await manager.handleTabRequest({ id: "g-status-rel", threadKey: "env:t2", request: { op: "status", tabRef: ref } });
    assert.equal(statusAfterRel.outcome.kind, "ok");
    const beforeClaimSurfaceGen = (statusAfterRel.outcome.value as { controller: string; surfaceGeneration: number }).surfaceGeneration;
    assert.equal((statusAfterRel.outcome.value as { controller: string }).controller, "human");

    // Mutating op before claim refuses user_in_control.
    const preClaimClick = await manager.handleTabRequest({
      id: "g-click-preclaim",
      threadKey: "env:t2",
      request: { op: "click", tabRef: ref, target: { kind: "point", point: { x: 10, y: 10 } } },
    });
    assert.deepEqual(preClaimClick.outcome, { kind: "refused", reason: "user_in_control" });

    // 3. claim transitions controller back to "agent" and bumps surfaceGeneration; mutating op requires fresh observe.
    const claimed = await manager.handleTabRequest({ id: "g-claim", threadKey: "env:t2", request: { op: "claim", tabRef: ref } });
    assert.equal(claimed.outcome.kind, "ok");
    const statusAfterClaim = await manager.handleTabRequest({ id: "g-status-claim", threadKey: "env:t2", request: { op: "status", tabRef: ref } });
    assert.equal(statusAfterClaim.outcome.kind, "ok");
    assert.equal((statusAfterClaim.outcome.value as { controller: string }).controller, "agent");
    assert.equal((statusAfterClaim.outcome.value as { surfaceGeneration: number }).surfaceGeneration, beforeClaimSurfaceGen + 1);

    const staleClick = await manager.handleTabRequest({
      id: "g-click-stale",
      threadKey: "env:t2",
      request: { op: "click", tabRef: ref, target: { kind: "point", point: { x: 10, y: 10 } } },
    });
    assert.deepEqual(staleClick.outcome, { kind: "refused", reason: "stale_generation" });

    // Fresh observe clears stale_generation -> click proceeds.
    const obs = await manager.handleTabRequest({ id: "g-obs-1", threadKey: "env:t2", request: { op: "observe", tabRef: ref } });
    assert.equal(obs.outcome.kind, "ok");

    // 4. Unknown-effect latch: when a mutating op fails with unknown/lost_channel, next mutating op is refused unavailable until observe!
    page.mouseClick = async () => { throw new Error("cdp channel dropped"); };
    const failedClick = await manager.handleTabRequest({
      id: "g-click-drop",
      threadKey: "env:t2",
      request: { op: "click", tabRef: ref, target: { kind: "point", point: { x: 10, y: 10 } } },
    });
    assert.deepEqual(failedClick.outcome, { kind: "unknown", reason: "lost_channel" });

    page.mouseClick = async () => undefined;
    const latchedClick = await manager.handleTabRequest({
      id: "g-click-latched",
      threadKey: "env:t2",
      request: { op: "click", tabRef: ref, target: { kind: "point", point: { x: 10, y: 10 } } },
    });
    assert.deepEqual(latchedClick.outcome, { kind: "refused", reason: "unavailable" });

    // Fresh observe clears unknown-effect latch -> subsequent click succeeds!
    const obsClear = await manager.handleTabRequest({ id: "g-obs-clear", threadKey: "env:t2", request: { op: "observe", tabRef: ref } });
    assert.equal(obsClear.outcome.kind, "ok");
    const recoveredClick = await manager.handleTabRequest({
      id: "g-click-recovered",
      threadKey: "env:t2",
      request: { op: "click", tabRef: ref, target: { kind: "point", point: { x: 10, y: 10 } } },
    });
    assert.equal(recoveredClick.outcome.kind, "ok");

    await manager.shutdown();
  });

  it("#602 polish: contextEgressGuard distinguishes concurrent createHelperPage from window.open and rel=noopener popups without counter race", async () => {
    const pageListeners: Array<(p: unknown) => void> = [];
    const emittedPopups: unknown[] = [];
    const makeFakePwPage = (label: string, openerVal: unknown) => ({
      label,
      isClosed: () => false,
      opener: async () => openerVal,
      on: () => undefined,
      close: async () => undefined,
    });

    let resolveNewPage!: (p: unknown) => void;
    const helperPageObj = makeFakePwPage("helper-tab", null);
    const windowOpenPopup = makeFakePwPage("window-open-popup", { label: "opener" });
    const noopenerPopup = makeFakePwPage("noopener-popup", null);

    const fakeContext = {
      addInitScript: async () => undefined,
      routeWebSocket: async () => undefined,
      on: (event: string, fn: (p: unknown) => void) => {
        if (event === "page") pageListeners.push(fn);
      },
      newCDPSession: async () => ({
        on: () => undefined,
        send: async () => ({}),
        detach: async () => undefined,
      }),
      newPage: () =>
        new Promise((resolve) => {
          resolveNewPage = resolve;
        }),
      pages: () => [],
      close: async () => undefined,
    };
    const fakeBrowser = {
      on: () => undefined,
      off: () => undefined,
      newContext: async () => fakeContext,
    };

    const guarded = await createGuardedPlaywrightContext(
      fakeBrowser as never,
      {
        viewport: { width: 1280, height: 800 },
        allowLoopback: true,
        onPopupPage: (popup: unknown) => emittedPopups.push(popup),
      },
    );

    // Start createHelperPage (in-flight).
    const helperPromise = guarded.createHelperPage();

    // While createHelperPage is in-flight, BOTH a window.open popup AND a rel=noopener popup fire on("page") BEFORE helperPageObj!
    for (const listener of pageListeners) listener(windowOpenPopup);
    for (const listener of pageListeners) listener(noopenerPopup);
    for (const listener of pageListeners) listener(helperPageObj);
    resolveNewPage(helperPageObj);

    const created = await helperPromise;
    assert.equal(created, helperPageObj);
    await new Promise((r) => setTimeout(r, 15));

    assert.equal(emittedPopups.length, 2, "Both true popups must be emitted, and helperPageObj must NOT be misclassified");
    assert.ok(emittedPopups.includes(windowOpenPopup));
    assert.ok(emittedPopups.includes(noopenerPopup));
    assert.equal(emittedPopups.includes(helperPageObj), false);

    await guarded.close();
  });

  const chromiumDiscovery = discoverBrowserExecutable();
  it.skipIf(!chromiumDiscovery.available)(
    "P1-2 (real headless Chromium): same-document #hash and history.pushState preserve post-fill secret fence; cross-document navigate and reload clear it",
    async () => {
      const server = NodeHttp.createServer((req, res) => {
        res.setHeader("Content-Type", "text/html; charset=utf-8");
        if (req.url === "/next") {
          res.end(`<!doctype html><html><head><title>Next Doc</title></head><body><p id="ok">fresh-doc</p></body></html>`);
          return;
        }
        res.end(`<!doctype html><html><head><title>Login</title></head><body>
          <input id="pw" type="password" />
          <a id="hash-link" href="#done">Jump hash</a>
          <button id="push-btn" type="button" onclick="history.pushState({}, '', '/spa-route')">Push SPA</button>
        </body></html>`);
      });
      await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
      const { port } = server.address() as AddressInfo;
      const origin = `http://127.0.0.1:${port}`;
      const manager = new TabManager({ allowLoopbackEgress: true });
      try {
        const opened = await manager.handleTabRequest({
          id: "hc-open-1",
          threadKey: "env:hc-fence",
          request: { op: "open", url: `${origin}/login` },
        });
        assert.equal(opened.outcome.kind, "ok");
        const tabRef = opened.outcome.tabRef;
        assert.ok(tabRef);

        const filled = await manager.handleTabRequest({
          id: "hc-fill-1",
          threadKey: "env:hc-fence",
          request: { op: "fill_secret", tabRef, origin, value: "RealChromiumSecret#99" },
        });
        assert.equal(filled.outcome.kind, "ok");

        // Same-document #hash navigation MUST keep evaluate, screenshot, and live_frame refused.
        const hashNav = await manager.handleTabRequest({
          id: "hc-hash-nav",
          threadKey: "env:hc-fence",
          request: { op: "navigate", tabRef, url: `${origin}/login#done` },
        });
        assert.equal(hashNav.outcome.kind, "ok");

        for (const [id, op] of [
          ["hc-eval-hash", "evaluate"],
          ["hc-shot-hash", "screenshot"],
          ["hc-frame-hash", "live_frame"],
        ] as const) {
          const req = op === "evaluate" ? { op, tabRef, expression: "document.getElementById('pw').value" } : { op, tabRef };
          const res = await manager.handleTabRequest({ id, threadKey: "env:hc-fence", request: req });
          assert.deepEqual(res.outcome, { kind: "refused", reason: "redaction_refused" }, `${op} must remain fenced after #hash`);
        }

        // Same-document history.pushState via in-page button click MUST ALSO keep fence active!
        const pushClick = await manager.handleTabRequest({
          id: "hc-push-click",
          threadKey: "env:hc-fence",
          request: { op: "click", tabRef, target: { kind: "selector", selector: "#push-btn" } },
        });
        assert.equal(pushClick.outcome.kind, "ok");
        const evalAfterPush = await manager.handleTabRequest({
          id: "hc-eval-push",
          threadKey: "env:hc-fence",
          request: { op: "evaluate", tabRef, expression: "document.getElementById('pw').value" },
        });
        assert.deepEqual(evalAfterPush.outcome, { kind: "refused", reason: "redaction_refused" }, "evaluate must remain fenced after history.pushState");

        // Real cross-document navigation clears the fence cleanly.
        const nextNav = await manager.handleTabRequest({
          id: "hc-next-nav",
          threadKey: "env:hc-fence",
          request: { op: "navigate", tabRef, url: `${origin}/next` },
        });
        assert.equal(nextNav.outcome.kind, "ok");
        const evalAfterCrossDoc = await manager.handleTabRequest({
          id: "hc-eval-next",
          threadKey: "env:hc-fence",
          request: { op: "evaluate", tabRef, expression: "document.getElementById('ok').textContent" },
        });
        assert.equal(evalAfterCrossDoc.outcome.kind, "ok");
        assert.deepEqual(evalAfterCrossDoc.outcome.value, { result: "fresh-doc" });

        // Re-fill on /login, verify fenced, then reload clears the fence cleanly.
        await manager.handleTabRequest({ id: "hc-back-login", threadKey: "env:hc-fence", request: { op: "navigate", tabRef, url: `${origin}/login` } });
        const filled2 = await manager.handleTabRequest({
          id: "hc-fill-2",
          threadKey: "env:hc-fence",
          request: { op: "fill_secret", tabRef, origin, value: "ReloadSecret#77" },
        });
        assert.equal(filled2.outcome.kind, "ok");
        assert.deepEqual(
          (await manager.handleTabRequest({ id: "hc-eval-pre-reload", threadKey: "env:hc-fence", request: { op: "evaluate", tabRef, expression: "1" } })).outcome,
          { kind: "refused", reason: "redaction_refused" },
        );
        const reloaded = await manager.handleTabRequest({ id: "hc-reload", threadKey: "env:hc-fence", request: { op: "reload", tabRef } });
        assert.equal(reloaded.outcome.kind, "ok");
        const evalPostReload = await manager.handleTabRequest({
          id: "hc-eval-post-reload",
          threadKey: "env:hc-fence",
          request: { op: "evaluate", tabRef, expression: "document.title" },
        });
        assert.equal(evalPostReload.outcome.kind, "ok");
        assert.deepEqual(evalPostReload.outcome.value, { result: "Login" });
      } finally {
        await manager.shutdown();
        await new Promise<void>((resolve) => server.close(() => resolve()));
      }
    },
    20_000,
  );
});
