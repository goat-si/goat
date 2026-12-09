import assert from "node:assert/strict";
import * as NodeHttp from "node:http";
import type { AddressInfo } from "node:net";
import { describe, it } from "vitest";
import { discoverBrowserExecutable } from "../src/browserDiscovery.ts";
import { createGuardedPlaywrightContext } from "../src/contextEgressGuard.ts";
import { playwrightBrowserLauncher, type PageLike } from "../src/pageAdapter.ts";
import { TabGuardStore } from "../src/tabGuards.ts";
import { TabManager } from "../src/tabManager.ts";
import { executeTabSecretFill } from "../src/tabSecretFill.ts";
import { createManager, FakePage } from "./fakeBrowserFixture.ts";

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

    // 3. Same-origin navigation keeps context-level taint (Wave 9 P0-2 Part B); closing the context clears taint -> fill_login succeeds.
    const nav = await manager.handleTabRequest({
      id: "sec-nav-fresh",
      threadKey: "env:t1",
      request: { op: "navigate", tabRef: ref, url: "https://vault.example/signin" },
    });
    assert.equal(nav.outcome.kind, "ok");

    const stillTaintedSameOrigin = await manager.handleTabRequest({
      id: "sec-fill-still-tainted",
      threadKey: "env:t1",
      request: {
        op: "fill_login",
        tabRef: ref,
        origin: "https://vault.example",
        credentials: { username: "alice@vault.example", password: "SuperSecretPassword!42" },
      },
    });
    assert.deepEqual(stillTaintedSameOrigin.outcome, { kind: "refused", reason: "redaction_refused" });

    // Closing the last tab in env:t1 retires the BrowserContext (clearThread); reopening starts a clean context.
    await manager.handleTabRequest({ id: "sec-close-tainted", threadKey: "env:t1", request: { op: "close", tabRef: ref } });
    const reopened = await manager.handleTabRequest({
      id: "sec-reopen-clean",
      threadKey: "env:t1",
      request: { op: "open", url: "https://vault.example/signin" },
    });
    assert.equal(reopened.outcome.kind, "ok");
    const cleanRef = reopened.outcome.tabRef!;
    const cleanPage = harness.pages[1]!;

    cleanPage.fillHook = () => ({ status: "ok", delivery: "complete", filledFields: ["username", "password"] });
    const filled = await manager.handleTabRequest({
      id: "sec-fill-login",
      threadKey: "env:t1",
      request: {
        op: "fill_login",
        tabRef: cleanRef,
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
      request: { op: "evaluate", tabRef: cleanRef, expression: "1+1" },
    });
    assert.deepEqual(fencedEval.outcome, { kind: "refused", reason: "redaction_refused" });

    const fencedShot = await manager.handleTabRequest({
      id: "sec-shot-fenced",
      threadKey: "env:t1",
      request: { op: "screenshot", tabRef: cleanRef },
    });
    assert.deepEqual(fencedShot.outcome, { kind: "refused", reason: "redaction_refused" });

    cleanPage.liveFrameHook = async () => ({ jpeg: Buffer.from([0xff, 0xd8, 0xff, 0xd9]), width: 720, height: 450 });
    const fencedFrame = await manager.handleTabRequest({
      id: "sec-frame-fenced",
      threadKey: "env:t1",
      request: { op: "live_frame", tabRef: cleanRef },
    });
    assert.deepEqual(fencedFrame.outcome, { kind: "refused", reason: "redaction_refused" });

    // 4b. Same-document #hash jump & SPA pushState (framenavigated) MUST NOT clear the post-fill secret fence!
    await manager.handleTabRequest({
      id: "sec-nav-hash",
      threadKey: "env:t1",
      request: { op: "navigate", tabRef: cleanRef, url: "https://vault.example/signin#done" },
    });
    cleanPage.emitNav("https://vault.example/spa-pushstate");
    assert.deepEqual(
      (await manager.handleTabRequest({ id: "sec-eval-after-hash", threadKey: "env:t1", request: { op: "evaluate", tabRef: cleanRef, expression: "1+1" } })).outcome,
      { kind: "refused", reason: "redaction_refused" },
    );
    assert.deepEqual(
      (await manager.handleTabRequest({ id: "sec-shot-after-hash", threadKey: "env:t1", request: { op: "screenshot", tabRef: cleanRef } })).outcome,
      { kind: "refused", reason: "redaction_refused" },
    );
    assert.deepEqual(
      (await manager.handleTabRequest({ id: "sec-frame-after-hash", threadKey: "env:t1", request: { op: "live_frame", tabRef: cleanRef } })).outcome,
      { kind: "refused", reason: "redaction_refused" },
    );

    // 5. Navigating to a new page clears the document fence, while filled secret stays redacted in evaluate/logs/fetch!
    const navAfter = await manager.handleTabRequest({
      id: "sec-nav-after",
      threadKey: "env:t1",
      request: { op: "navigate", tabRef: cleanRef, url: "https://vault.example/home" },
    });
    assert.equal(navAfter.outcome.kind, "ok");

    cleanPage.evaluateHook = async () => ({ ok: true, value: "leaked=SuperSecretPassword!42" });
    const postEval = await manager.handleTabRequest({
      id: "sec-eval-post-nav",
      threadKey: "env:t1",
      request: { op: "evaluate", tabRef: cleanRef, expression: "document.body.innerText" },
    });
    assert.equal(postEval.outcome.kind, "ok");
    assert.equal(JSON.stringify(postEval.outcome).includes("SuperSecretPassword!42"), false, "filled secret must stay redacted across navigations");

    // 6. fill_card works on an untainted origin document and binds its fence to the document's loaderId (bfcache-safe).
    let liveLoaderId = "loader-home";
    const origSendCdp = cleanPage.sendCdp.bind(cleanPage);
    cleanPage.sendCdp = async (method, params) => {
      if (method === "Page.getFrameTree") return { frameTree: { frame: { loaderId: liveLoaderId } } };
      return origSendCdp(method, params);
    };
    const origGoto = cleanPage.goto.bind(cleanPage);
    cleanPage.goto = async (url: string) => {
      await origGoto(url);
      if (url.endsWith("/checkout")) liveLoaderId = "loader-checkout";
      else if (url.endsWith("/done")) liveLoaderId = "loader-done";
    };
    await manager.handleTabRequest({
      id: "sec-nav-checkout",
      threadKey: "env:t1",
      request: { op: "navigate", tabRef: cleanRef, url: "https://checkout.example/checkout" },
    });
    cleanPage.fillHook = () => ({ status: "ok", delivery: "complete", filledFields: ["number", "cvc"] });
    const cardFill = await manager.handleTabRequest({
      id: "sec-fill-card",
      threadKey: "env:t1",
      request: { op: "fill_card", tabRef: cleanRef, origin: "https://checkout.example", card: { number: "4111111111111111", cvc: "987" } },
    });
    assert.equal(cardFill.outcome.kind, "ok");
    assert.equal(JSON.stringify(cardFill.outcome).includes("4111111111111111"), false);

    // Navigate away (new loaderId clears docGeneration fence), then restore checkout via bfcache (old loaderId returns -> STILL fenced!).
    await manager.handleTabRequest({
      id: "sec-nav-done",
      threadKey: "env:t1",
      request: { op: "navigate", tabRef: cleanRef, url: "https://checkout.example/done" },
    });
    liveLoaderId = "loader-checkout";
    for (const [id, op] of [
      ["sec-card-bfcache-eval", "evaluate"],
      ["sec-card-bfcache-shot", "screenshot"],
      ["sec-card-bfcache-frame", "live_frame"],
    ] as const) {
      const req: Record<string, unknown> = op === "evaluate" ? { op, tabRef: cleanRef, expression: "1" } : { op, tabRef: cleanRef };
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

        // Same-document #hash navigation MUST keep evaluate, screenshot, live_frame, and fetch refused.
        const hashNav = await manager.handleTabRequest({
          id: "hc-hash-nav",
          threadKey: "env:hc-fence",
          request: { op: "navigate", tabRef, url: `${origin}/login#done` },
        });
        assert.equal(hashNav.outcome.kind, "ok");

        for (const [id, op] of [["hc-eval-hash", "evaluate"], ["hc-shot-hash", "screenshot"], ["hc-frame-hash", "live_frame"], ["hc-fetch-hash", "fetch"]] as const) {
          const req = op === "evaluate" ? { op, tabRef, expression: "document.getElementById('pw').value" } : op === "fetch" ? { op, tabRef, url: `${origin}/next` } : { op, tabRef };
          const res = await manager.handleTabRequest({ id, threadKey: "env:hc-fence", request: req });
          assert.deepEqual(res.outcome, { kind: "refused", reason: "redaction_refused" }, `${op} must remain fenced after #hash`);
        }

        // Same-document history.pushState via in-page button click MUST ALSO keep fence active!
        assert.equal((await manager.handleTabRequest({ id: "hc-push-click", threadKey: "env:hc-fence", request: { op: "click", tabRef, target: { kind: "selector", selector: "#push-btn" } } })).outcome.kind, "ok");
        assert.deepEqual(
          (await manager.handleTabRequest({ id: "hc-eval-push", threadKey: "env:hc-fence", request: { op: "evaluate", tabRef, expression: "document.getElementById('pw').value" } })).outcome,
          { kind: "refused", reason: "redaction_refused" },
          "evaluate must remain fenced after history.pushState",
        );

        // Real cross-document navigation clears the fence cleanly.
        assert.equal((await manager.handleTabRequest({ id: "hc-next-nav", threadKey: "env:hc-fence", request: { op: "navigate", tabRef, url: `${origin}/next` } })).outcome.kind, "ok");
        const evalAfterCrossDoc = await manager.handleTabRequest({ id: "hc-eval-next", threadKey: "env:hc-fence", request: { op: "evaluate", tabRef, expression: "document.getElementById('ok').textContent" } });
        assert.equal(evalAfterCrossDoc.outcome.kind, "ok");
        assert.deepEqual(evalAfterCrossDoc.outcome.value, { result: "fresh-doc" });
        const fetchAfterCrossDoc = await manager.handleTabRequest({ id: "hc-fetch-next", threadKey: "env:hc-fence", request: { op: "fetch", tabRef, url: `${origin}/next`, format: "text" } });
        assert.equal(fetchAfterCrossDoc.outcome.kind, "ok");
        assert.ok(String((fetchAfterCrossDoc.outcome.value as { text?: string }).text ?? "").includes("fresh-doc"));

        // Going back to the filled history entry re-engages the fence (bfcache or not, the restored form may hold the value).
        assert.equal(
          (await manager.handleTabRequest({ id: "hc-back", threadKey: "env:hc-fence", request: { op: "history", tabRef, direction: "back" } })).outcome.kind,
          "ok",
        );
        assert.deepEqual(
          (await manager.handleTabRequest({ id: "hc-eval-back", threadKey: "env:hc-fence", request: { op: "evaluate", tabRef, expression: "document.getElementById('pw').value" } })).outcome,
          { kind: "refused", reason: "redaction_refused" },
          "evaluate must be fenced again after going back to the filled history entry",
        );

        // Re-fill on /login in a fresh context (since hc-eval-next tainted env:hc-fence on origin): a reload keeps the
        // same history entry and stays fenced; a new entry clears it.
        const opened2 = await manager.handleTabRequest({
          id: "hc-open-2",
          threadKey: "env:hc-fence-reload",
          request: { op: "open", url: `${origin}/login` },
        });
        assert.equal(opened2.outcome.kind, "ok");
        const tabRef2 = opened2.outcome.tabRef!;
        const filled2 = await manager.handleTabRequest({
          id: "hc-fill-2",
          threadKey: "env:hc-fence-reload",
          request: { op: "fill_secret", tabRef: tabRef2, origin, value: "ReloadSecret#77" },
        });
        assert.equal(filled2.outcome.kind, "ok");
        assert.deepEqual(
          (await manager.handleTabRequest({ id: "hc-eval-pre-reload", threadKey: "env:hc-fence-reload", request: { op: "evaluate", tabRef: tabRef2, expression: "1" } })).outcome,
          { kind: "refused", reason: "redaction_refused" },
        );
        const reloaded = await manager.handleTabRequest({ id: "hc-reload", threadKey: "env:hc-fence-reload", request: { op: "reload", tabRef: tabRef2 } });
        assert.equal(reloaded.outcome.kind, "ok");
        assert.deepEqual(
          (await manager.handleTabRequest({ id: "hc-eval-post-reload", threadKey: "env:hc-fence-reload", request: { op: "evaluate", tabRef: tabRef2, expression: "document.title" } })).outcome,
          { kind: "refused", reason: "redaction_refused" },
          "a reload of the filled history entry must stay fenced",
        );
        assert.equal(
          (await manager.handleTabRequest({ id: "hc-next-nav-2", threadKey: "env:hc-fence-reload", request: { op: "navigate", tabRef: tabRef2, url: `${origin}/next` } })).outcome.kind,
          "ok",
        );
        const evalOnNewEntry = await manager.handleTabRequest({
          id: "hc-eval-new-entry",
          threadKey: "env:hc-fence-reload",
          request: { op: "evaluate", tabRef: tabRef2, expression: "document.getElementById('ok').textContent" },
        });
        assert.equal(evalOnNewEntry.outcome.kind, "ok");
        assert.deepEqual(evalOnNewEntry.outcome.value, { result: "fresh-doc" });
      } finally {
        await manager.shutdown();
        await new Promise<void>((resolve) => server.close(() => resolve()));
      }
    },
    20_000,
  );

  it("Wave 9 P0-2 Part A: cross-tab same-origin evaluate/screenshot/live_frame stay fenced while unrelated-origin sibling succeeds", async () => {
    const { manager, harness } = createManager();
    try {
      const openA = await manager.handleTabRequest({
        id: "w9-p02a-open-a",
        threadKey: "env:w9-p02a",
        request: { op: "open", url: "https://app.example/login" },
      });
      const openB = await manager.handleTabRequest({
        id: "w9-p02a-open-b",
        threadKey: "env:w9-p02a",
        request: { op: "open", url: "https://app.example/dashboard" },
      });
      const openC = await manager.handleTabRequest({
        id: "w9-p02a-open-c",
        threadKey: "env:w9-p02a",
        request: { op: "open", url: "https://other.example/docs" },
      });
      assert.equal(openA.outcome.kind, "ok");
      assert.equal(openB.outcome.kind, "ok");
      assert.equal(openC.outcome.kind, "ok");
      const refA = openA.outcome.tabRef!;
      const refB = openB.outcome.tabRef!;
      const refC = openC.outcome.tabRef!;
      const pageA = harness.pages[0]!;
      const pageB = harness.pages[1]!;
      const pageC = harness.pages[2]!;

      const synthUser = ["alice", "w9"].join("@") + ".example";
      const synthPass = ["pw", "wave9", "fence", "01"].join("-");
      pageA.evaluateHook = async () => ({
        ok: true,
        value: { status: "ok", delivery: "complete", filledFields: ["username", "password"] },
      });
      const fillA = await manager.handleTabRequest({
        id: "w9-p02a-fill-a",
        threadKey: "env:w9-p02a",
        request: {
          op: "fill_login",
          tabRef: refA,
          origin: "https://app.example",
          credentials: { username: synthUser, password: synthPass },
        },
      });
      assert.equal(fillA.outcome.kind, "ok");

      // Same-origin sibling Tab B MUST fail closed on evaluate, screenshot, and live_frame.
      pageB.evaluateHook = async () => ({ ok: true, value: "should-not-run" });
      const evalB = await manager.handleTabRequest({
        id: "w9-p02a-eval-b",
        threadKey: "env:w9-p02a",
        request: { op: "evaluate", tabRef: refB, expression: "window.opener?.document?.title" },
      });
      assert.deepEqual(evalB.outcome, { kind: "refused", reason: "redaction_refused" });

      const shotB = await manager.handleTabRequest({
        id: "w9-p02a-shot-b",
        threadKey: "env:w9-p02a",
        request: { op: "screenshot", tabRef: refB },
      });
      assert.deepEqual(shotB.outcome, { kind: "refused", reason: "redaction_refused" });

      // Unrelated-origin sibling Tab C MUST remain unaffected.
      pageC.evaluateHook = async () => ({ ok: true, value: "public-docs" });
      const evalC = await manager.handleTabRequest({
        id: "w9-p02a-eval-c",
        threadKey: "env:w9-p02a",
        request: { op: "evaluate", tabRef: refC, expression: "document.title" },
      });
      assert.equal(evalC.outcome.kind, "ok");
      assert.deepEqual(evalC.outcome.value, { result: "public-docs" });

      // Cross-document navigation on Tab A clears Tab A's active fence -> sibling Tab B evaluate succeeds.
      const navA = await manager.handleTabRequest({
        id: "w9-p02a-nav-a",
        threadKey: "env:w9-p02a",
        request: { op: "navigate", tabRef: refA, url: "https://app.example/home" },
      });
      assert.equal(navA.outcome.kind, "ok");

      pageB.evaluateHook = async () => ({ ok: true, value: "dashboard-ok" });
      const evalBAfterNav = await manager.handleTabRequest({
        id: "w9-p02a-eval-b-after",
        threadKey: "env:w9-p02a",
        request: { op: "evaluate", tabRef: refB, expression: "document.title" },
      });
      assert.equal(evalBAfterNav.outcome.kind, "ok");
      assert.deepEqual(evalBAfterNav.outcome.value, { result: "dashboard-ok" });
    } finally {
      await manager.shutdown();
    }
  });

  it("Wave 9 P0-2 Part B: closing Tab A after evaluate preserves same-origin taint for Tab B until clearThread, leaving unrelated Tab C unaffected", async () => {
    const { manager, harness } = createManager();
    try {
      const openA = await manager.handleTabRequest({
        id: "w9-p02b-open-a",
        threadKey: "env:w9-p02b",
        request: { op: "open", url: "https://app.example/worker-install" },
      });
      const openB = await manager.handleTabRequest({
        id: "w9-p02b-open-b",
        threadKey: "env:w9-p02b",
        request: { op: "open", url: "https://app.example/login" },
      });
      const openC = await manager.handleTabRequest({
        id: "w9-p02b-open-c",
        threadKey: "env:w9-p02b",
        request: { op: "open", url: "https://other.example/login" },
      });
      assert.equal(openA.outcome.kind, "ok");
      assert.equal(openB.outcome.kind, "ok");
      assert.equal(openC.outcome.kind, "ok");
      const refA = openA.outcome.tabRef!;
      const refB = openB.outcome.tabRef!;
      const refC = openC.outcome.tabRef!;
      const pageA = harness.pages[0]!;
      const pageB = harness.pages[1]!;
      const pageC = harness.pages[2]!;

      // Tab A runs evaluate, then closes (deleteTab) while BrowserContext stays open via Tab B/C.
      pageA.evaluateHook = async () => ({ ok: true, value: "sw-planted" });
      const evalA = await manager.handleTabRequest({
        id: "w9-p02b-eval-a",
        threadKey: "env:w9-p02b",
        request: { op: "evaluate", tabRef: refA, expression: "1+1" },
      });
      assert.equal(evalA.outcome.kind, "ok");

      const closeA = await manager.handleTabRequest({
        id: "w9-p02b-close-a",
        threadKey: "env:w9-p02b",
        request: { op: "close", tabRef: refA },
      });
      assert.equal(closeA.outcome.kind, "ok");

      // Same-origin Tab B MUST still be tainted -> fill_secret refused redaction_refused.
      const synthVal = ["sec", "wave9", "taint", "02"].join("-");
      pageB.fillHook = () => ({ status: "ok" });
      const fillB = await manager.handleTabRequest({
        id: "w9-p02b-fill-b",
        threadKey: "env:w9-p02b",
        request: { op: "fill_secret", tabRef: refB, origin: "https://app.example", value: synthVal },
      });
      assert.deepEqual(fillB.outcome, { kind: "refused", reason: "redaction_refused" });

      // Unrelated-origin Tab C MUST succeed.
      pageC.fillHook = () => ({ status: "ok" });
      const fillC = await manager.handleTabRequest({
        id: "w9-p02b-fill-c",
        threadKey: "env:w9-p02b",
        request: { op: "fill_secret", tabRef: refC, origin: "https://other.example", value: synthVal },
      });
      assert.equal(fillC.outcome.kind, "ok");

      // Closing remaining tabs retires the thread BrowserContext (clearThread) -> fresh tab on https://app.example succeeds.
      await manager.handleTabRequest({ id: "w9-p02b-close-b", threadKey: "env:w9-p02b", request: { op: "close", tabRef: refB } });
      await manager.handleTabRequest({ id: "w9-p02b-close-c", threadKey: "env:w9-p02b", request: { op: "close", tabRef: refC } });

      const openD = await manager.handleTabRequest({
        id: "w9-p02b-open-d",
        threadKey: "env:w9-p02b",
        request: { op: "open", url: "https://app.example/login" },
      });
      assert.equal(openD.outcome.kind, "ok");
      const pageD = harness.pages[3]!;
      pageD.fillHook = () => ({ status: "ok" });
      const fillD = await manager.handleTabRequest({
        id: "w9-p02b-fill-d",
        threadKey: "env:w9-p02b",
        request: { op: "fill_secret", tabRef: openD.outcome.tabRef!, origin: "https://app.example", value: synthVal },
      });
      assert.equal(fillD.outcome.kind, "ok");
    } finally {
      await manager.shutdown();
    }
  });

  it("Wave 9 P1-8 Part A: mid-fill same-origin navigation TOCTOU fences the tab fail-closed on every document it held", async () => {
    const ctxFor = (guards: TabGuardStore, page: FakePage, requestId: string) => ({
      tabId: "tab-a",
      threadKey: "env:w9-p18a",
      page,
      guards,
      requestId,
      remainingMs: () => 5000,
    });
    const synthVal = ["sec", "wave9", "toctou", "03"].join("-");
    {
      const guards = new TabGuardStore();
      guards.registerTab("tab-a", "env:w9-p18a");
      guards.registerTab("tab-b", "env:w9-p18a");
      const page = new FakePage();
      await page.goto("https://app.example/login");
      const preLoader = page.loaderId;
      page.fillHook = async () => {
        // A same-origin cross-document navigation commits while the in-page fill runs.
        await page.goto("https://app.example/next");
        guards.onDocumentReplaced("tab-a", { beforeLoaderId: preLoader, afterLoaderId: page.loaderId, forceCrossDoc: true });
        return { status: "ok", delivery: "complete" };
      };
      const outcome = await executeTabSecretFill(ctxFor(guards, page, "req-toctou-1"), "fill_secret", { origin: "https://app.example", value: synthVal });
      assert.equal(outcome.kind, "ok");
      assert.equal(guards.isSecretFenced("tab-a", page.loaderId, "https://app.example", page.historyEntryId), true, "post-fill document must be fenced");
      assert.equal(guards.isSecretFenced("tab-a", preLoader, "https://app.example"), true, "pre-fill document must stay fenced");
      // The document changed mid-fill, so which one holds the value is unknown: the tab stays fenced on later documents.
      guards.onDocumentReplaced("tab-a", { beforeLoaderId: page.loaderId, afterLoaderId: "loader-later", forceCrossDoc: true });
      assert.equal(guards.isSecretFenced("tab-a", "loader-later", "https://app.example", 999), true, "mid-fill navigation must fail closed");
      assert.equal(guards.isSecretFenced("tab-b", "loader-b", "https://app.example"), true, "same-origin sibling must stay fenced");
      assert.equal(guards.isSecretFenced("tab-b", "loader-b", "https://other.example"), false, "an unrelated origin is not fenced");
    }
    {
      // A CDP call that fails while the page may have run the fill settles as unknown and fences fail-closed.
      const guards = new TabGuardStore();
      guards.registerTab("tab-a", "env:w9-p18a");
      const page = new FakePage();
      await page.goto("https://app.example/login");
      page.fillHook = () => {
        throw new Error("cdp_aborted_mid_fill");
      };
      const outcome = await executeTabSecretFill(ctxFor(guards, page, "req-toctou-2"), "fill_secret", { origin: "https://app.example", value: synthVal });
      assert.deepEqual(outcome, { kind: "unknown", reason: "lost_channel" });
      guards.onDocumentReplaced("tab-a", { beforeLoaderId: page.loaderId, afterLoaderId: "loader-after-throw", forceCrossDoc: true });
      assert.equal(guards.isSecretFenced("tab-a", "loader-after-throw", "https://app.example", 998), true, "an uncertain fill must fail closed");
    }
  });

  it("Wave 9 P1-8 Part B: fill_login and fill_card honor target:{kind:'ref'} via DOM.resolveNode/Runtime.callFunctionOn instead of dropping to document", async () => {
    const guards = new TabGuardStore();
    guards.registerTab("tab-ref", "env:w9-p18b");
    const page = new FakePage();
    page.currentUrl = "https://app.example/checkout";
    let evalCalled = false;
    page.evaluateHook = async () => {
      evalCalled = true;
      return { ok: true, value: { status: "ok", delivery: "complete", filledFields: ["username", "password"] } };
    };
    const resolvedBackendIds: number[] = [];
    const callFnObjects: string[] = [];
    page.sendCdp = async (method, params) => {
      if (method === "Page.getFrameTree") return { frameTree: { frame: { loaderId: "loader-ref-1" } } };
      if (method === "DOM.resolveNode") {
        const id = Number(params?.["backendNodeId"]);
        resolvedBackendIds.push(id);
        if (id === 999) return {};
        return { object: { objectId: `obj-${id}` } };
      }
      if (method === "Runtime.callFunctionOn") {
        callFnObjects.push(String(params?.["objectId"]));
        return { result: { value: { status: "ok", delivery: "complete", filledFields: ["username", "password"] } } };
      }
      return {};
    };

    const synthUser = ["bob", "w9"].join("@") + ".example";
    const synthPass = ["pw", "wave9", "ref", "04"].join("-");
    const loginRes = await executeTabSecretFill(
      {
        tabId: "tab-ref",
        threadKey: "env:w9-p18b",
        page,
        guards,
        requestId: "req-ref-login",
        remainingMs: () => 5000,
      },
      "fill_login",
      {
        origin: "https://app.example",
        target: { kind: "ref", elementRef: { backendNodeId: 42 } },
        credentials: { username: synthUser, password: synthPass },
      },
    );
    assert.equal(loginRes.kind, "ok");
    assert.equal(evalCalled, false, "fill_login with ref must not silently fall back to document evaluateExpression");
    assert.deepEqual(resolvedBackendIds, [42]);
    assert.deepEqual(callFnObjects, ["obj-42"]);

    const synthCard = ["4111", "2222", "3333", "4444"].join("");
    const synthCvc = ["9", "8", "7"].join("");
    const cardRes = await executeTabSecretFill(
      {
        tabId: "tab-ref",
        threadKey: "env:w9-p18b",
        page,
        guards,
        requestId: "req-ref-card",
        remainingMs: () => 5000,
      },
      "fill_card",
      {
        origin: "https://app.example",
        target: { kind: "ref", elementRef: { backendNodeId: 77 } },
        card: { number: synthCard, cvc: synthCvc },
      },
    );
    assert.equal(cardRes.kind, "ok");
    assert.equal(evalCalled, false, "fill_card with ref must not silently fall back to document evaluateExpression");
    assert.deepEqual(resolvedBackendIds, [42, 77]);
    assert.deepEqual(callFnObjects, ["obj-42", "obj-77"]);

    // Unresolvable ref must refuse field_mismatch rather than silently filling document.
    const missingRefRes = await executeTabSecretFill(
      {
        tabId: "tab-ref",
        threadKey: "env:w9-p18b",
        page,
        guards,
        requestId: "req-ref-missing",
        remainingMs: () => 5000,
      },
      "fill_login",
      {
        origin: "https://app.example",
        target: { kind: "ref", elementRef: { backendNodeId: 999 } },
        credentials: { username: synthUser, password: synthPass },
      },
    );
    // Nothing was typed, so the refusal is one the host treats as nothing sent (it keeps a one-use ref).
    assert.deepEqual(missingRefRes, { kind: "refused", reason: "stale_generation" });
    assert.equal(evalCalled, false);
  });

  it.skipIf(!chromiumDiscovery.available)(
    "Wave 9 P1-8 Part B (real headless Chromium): fill_login and fill_card with target:{kind:'ref'} scope strictly to the targeted form and never leak to sibling forms",
    async () => {
      const server = NodeHttp.createServer((req, res) => {
        res.setHeader("Content-Type", "text/html; charset=utf-8");
        if (req.url === "/cards") {
          res.end(`<!doctype html><html><body>
            <form id="card-a">
              <input id="card-a-num" autocomplete="cc-number" aria-label="Card A Number" />
              <input id="card-a-cvc" autocomplete="cc-csc" aria-label="Card A CVC" />
              <button id="pay-a" type="button">Pay A</button>
            </form>
            <form id="card-b">
              <input id="card-b-num" autocomplete="cc-number" aria-label="Card B Number" />
              <input id="card-b-cvc" autocomplete="cc-csc" aria-label="Card B CVC" />
              <button id="pay-b" type="button">Pay B</button>
            </form>
            <button id="empty-btn" type="button">Unrelated</button>
          </body></html>`);
          return;
        }
        res.end(`<!doctype html><html><body>
          <form id="form-a">
            <input id="user-a" autocomplete="username" aria-label="User A" />
            <input id="pass-a" type="password" aria-label="Pass A" />
            <button id="login-a" type="button">Login A</button>
          </form>
          <form id="form-b">
            <input id="user-b" autocomplete="username" aria-label="User B" />
            <input id="pass-b" type="password" aria-label="Pass B" />
            <button id="login-b" type="button">Login B</button>
          </form>
          <button id="outside-btn" type="button">Outside</button>
        </body></html>`);
      });
      await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
      const { port } = server.address() as AddressInfo;
      const origin = `http://127.0.0.1:${port}`;
      const capturedPages: PageLike[] = [];
      const manager = new TabManager({
        allowLoopbackEgress: true,
        browserLauncher: async (launchOpts) => {
          const browser = await playwrightBrowserLauncher(launchOpts);
          return {
            ...browser,
            async newContext(ctxOpts) {
              const ctx = await browser.newContext(ctxOpts);
              return {
                ...ctx,
                async newPage() {
                  const p = await ctx.newPage();
                  capturedPages.push(p);
                  return p;
                },
              };
            },
          };
        },
      });
      const queryCdpBackendNodeId = async (page: PageLike, selector: string): Promise<number> => {
        const doc = (await page.sendCdp!("DOM.getDocument", { depth: 0 })) as { root: { nodeId: number } };
        const q = (await page.sendCdp!("DOM.querySelector", { nodeId: doc.root.nodeId, selector })) as { nodeId: number };
        const desc = (await page.sendCdp!("DOM.describeNode", { nodeId: q.nodeId })) as { node: { backendNodeId: number } };
        return desc.node.backendNodeId;
      };
      try {
        // 1. fill_login targeting an element inside #form-b via real CDP ref must fill ONLY #form-b, leaving #form-a empty.
        const openLogin = await manager.handleTabRequest({
          id: "hc-ref-open-login",
          threadKey: "env:hc-ref-login",
          request: { op: "open", url: `${origin}/login` },
        });
        assert.equal(openLogin.outcome.kind, "ok");
        const loginRef = openLogin.outcome.tabRef!;
        const loginPage = capturedPages[0]!;
        const formBBtnBackendId = await queryCdpBackendNodeId(loginPage, "#login-b");
        const outsideBtnBackendId = await queryCdpBackendNodeId(loginPage, "#outside-btn");

        const synthUser = ["carol", "w9"].join("@") + ".example";
        const synthPass = ["pw", "wave9", "formb", "05"].join("-");

        // Targeting an element outside any form must refuse field_mismatch rather than falling back to #form-a.
        const badTarget = await manager.handleTabRequest({
          id: "hc-ref-login-outside",
          threadKey: "env:hc-ref-login",
          request: {
            op: "fill_login",
            tabRef: loginRef,
            origin,
            target: { kind: "ref", elementRef: { backendNodeId: outsideBtnBackendId } },
            credentials: { username: synthUser, password: synthPass },
          },
        });
        assert.deepEqual(badTarget.outcome, { kind: "refused", reason: "field_mismatch" });

        // Targeting Login B button inside #form-b fills #form-b only.
        const goodLogin = await manager.handleTabRequest({
          id: "hc-ref-login-b",
          threadKey: "env:hc-ref-login",
          request: {
            op: "fill_login",
            tabRef: loginRef,
            origin,
            target: { kind: "ref", elementRef: { backendNodeId: formBBtnBackendId } },
            credentials: { username: synthUser, password: synthPass },
          },
        });
        assert.equal(goodLogin.outcome.kind, "ok");
        assert.deepEqual(goodLogin.outcome.value, { filled: true, delivery: "complete", filledFields: ["username", "password"] });

        // Observe reflects filled state: #form-a inputs must be unfilled, #form-b inputs must be filled!
        const obsAfterLogin = await manager.handleTabRequest({
          id: "hc-ref-obs-login-after",
          threadKey: "env:hc-ref-login",
          request: { op: "observe", tabRef: loginRef },
        });
        assert.equal(obsAfterLogin.outcome.kind, "ok");
        const afterLoginEls = (
          obsAfterLogin.outcome.value as { elements: Array<{ name?: string; field?: { kind?: string; filled?: boolean } }> }
        ).elements;
        assert.equal(afterLoginEls.find((e) => e.name === "User A")?.field?.filled, false);
        assert.equal(afterLoginEls.find((e) => e.name === "User B")?.field?.filled, true);
        const pwInputs = afterLoginEls.filter((e) => e.field?.kind === "password");
        assert.equal(pwInputs.length, 2);
        assert.equal(pwInputs[0]?.field?.filled, false, "Form A password must remain empty");
        assert.equal(pwInputs[1]?.field?.filled, true, "Form B password must be filled");

        // 2. fill_card targeting an element inside #card-b via real CDP ref must fill ONLY #card-b, leaving #card-a empty.
        const openCards = await manager.handleTabRequest({
          id: "hc-ref-open-cards",
          threadKey: "env:hc-ref-cards",
          request: { op: "open", url: `${origin}/cards` },
        });
        assert.equal(openCards.outcome.kind, "ok");
        const cardsRef = openCards.outcome.tabRef!;
        const cardsPage = capturedPages[1]!;
        const payBBtnBackendId = await queryCdpBackendNodeId(cardsPage, "#pay-b");

        const synthCard = ["4111", "2222", "3333", "4444"].join("");
        const synthCvc = ["9", "8", "7"].join("");
        const goodCard = await manager.handleTabRequest({
          id: "hc-ref-card-b",
          threadKey: "env:hc-ref-cards",
          request: {
            op: "fill_card",
            tabRef: cardsRef,
            origin,
            target: { kind: "ref", elementRef: { backendNodeId: payBBtnBackendId } },
            card: { number: synthCard, cvc: synthCvc },
          },
        });
        assert.equal(goodCard.outcome.kind, "ok");
        assert.deepEqual(goodCard.outcome.value, { filled: true, delivery: "complete", filledFields: ["number", "cvc"] });

        const obsAfterCard = await manager.handleTabRequest({
          id: "hc-ref-obs-cards-after",
          threadKey: "env:hc-ref-cards",
          request: { op: "observe", tabRef: cardsRef },
        });
        assert.equal(obsAfterCard.outcome.kind, "ok");
        const afterCardEls = (
          obsAfterCard.outcome.value as { elements: Array<{ name?: string; field?: { filled?: boolean } }> }
        ).elements;
        const cardInputs = afterCardEls.filter((e) => e.field !== undefined);
        assert.equal(cardInputs.length, 4);
        assert.equal(cardInputs[0]?.field?.filled, false, "Card A number must remain empty");
        assert.equal(cardInputs[1]?.field?.filled, false, "Card A CVC must remain empty");
        assert.equal(cardInputs[2]?.field?.filled, true, "Card B number must be filled");
        assert.equal(cardInputs[3]?.field?.filled, true, "Card B CVC must be filled");
      } finally {
        await manager.shutdown();
        await new Promise<void>((resolve) => server.close(() => resolve()));
      }
    },
    20_000,
  );
});
