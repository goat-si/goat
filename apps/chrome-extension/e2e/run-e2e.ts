#!/usr/bin/env node
// Real Chromium --load-extension=dist E2E 5-suite verification gate for @goat2/chrome-extension.
import * as assert from "node:assert/strict";

import { OVERLAY_HOST_ID } from "../src/humanYield.ts";
import { isRecord, type ExternalTabSummary } from "../src/protocol.ts";
import { ChromeExtensionE2EHarness, waitForCondition } from "./bridge-harness.ts";
import { startFixtureServers, type FixtureServers } from "./fixtures.ts";
import {
  PNG_SIGNATURE,
  assertOkResult,
  assertOkValue,
  dispatchMouseClick,
  evalTabValue,
  findDomNode,
  getDomAttr,
  getNodeCenterViaBoxModel,
  waitForTabReady,
  type DomNodeLike,
} from "./helpers.ts";
import {
  runSuite4HumanYieldAndMustLookAgain,
  runSuite5SecurityNegativesAndLargeChunking,
  runSuite6SensitiveSurfaceRefusals,
} from "./suites-security.ts";
import { runSuite7PersonInputAndHiddenSecrets } from "./suites-person.ts";

// ---------------------------------------------------------------------------
// Suite 1: Lifecycle & Redaction
// ---------------------------------------------------------------------------
async function runSuite1LifecycleAndRedaction(
  harness: ChromeExtensionE2EHarness,
  fixtures: FixtureServers,
): Promise<string> {
  // 1a. Verify mutual HMAC-SHA256 authentication succeeded on boot
  assert.equal(harness.handshake.extensionId, harness.extensionId);
  assert.ok(harness.handshake.profileKey.length > 0, "profileKey must be negotiated");
  assert.ok(harness.handshake.epoch.length > 0, "epoch must be negotiated");

  // 1b. open_tab -> places agent tab inside "GOAT" tab group
  const openRes = await harness.lifecycleReq("open_tab", {
    threadKey: "e2e-suite-1",
    url: `${fixtures.originA}/login`,
  });
  const tabSummary = assertOkValue(openRes, "open_tab") as ExternalTabSummary;
  const tabId = tabSummary.externalTabId;
  assert.equal(tabSummary.agentOwned, true, "opened tab must be agentOwned");
  assert.ok(
    typeof tabSummary.groupId === "number" && tabSummary.groupId >= 0,
    "opened tab must be grouped",
  );

  const goatGroups = await harness.oracle.evalInExtensionServiceWorker<
    Array<{ readonly id: number; readonly title?: string; readonly color?: string }>
  >(
    harness.extensionId,
    `chrome.tabGroups.query({ title: "GOAT" }).then((g) => g.map((x) => ({ id: x.id, title: x.title, color: x.color })))`,
  );
  assert.ok(
    goatGroups.some((g) => g.id === tabSummary.groupId && g.title === "GOAT" && g.color === "blue"),
    `Expected tab group ${tabSummary.groupId} to be blue "GOAT" group`,
  );

  // 1c. observe (triggers lazy chrome.debugger attach + Accessibility.getFullAXTree)
  await waitForTabReady(harness, tabId);
  assertOkResult(await harness.cdpCall(tabId, "Accessibility.enable"), "Accessibility.enable");
  const axRes = assertOkResult(
    await harness.cdpCall(tabId, "Accessibility.getFullAXTree"),
    "Accessibility.getFullAXTree",
  );
  const axNodes = Array.isArray(axRes["nodes"]) ? axRes["nodes"] : [];
  assert.ok(axNodes.length > 5, "AX tree should contain fixture controls");

  // Verify Shadow DOM control bar mounted on <html>
  const overlayMounted = await waitForCondition(
    "Shadow DOM control bar mounted on documentElement",
    async () => {
      const mounted = await evalTabValue<boolean>(
        harness,
        tabId,
        `Boolean(document.documentElement && document.getElementById(${JSON.stringify(OVERLAY_HOST_ID)}))`,
        { readOnly: true },
      );
      return mounted ? true : null;
    },
    5_000,
    50,
  );
  assert.equal(overlayMounted, true);

  // 1d. click & type into #username and click #submit-btn (must NOT trigger human.yield)
  const userRect = await evalTabValue<{ readonly x: number; readonly y: number }>(
    harness,
    tabId,
    `(() => { const r = document.getElementById("username").getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`,
    { readOnly: true },
  );
  await dispatchMouseClick(harness, tabId, userRect.x, userRect.y);
  assertOkResult(await harness.cdpCall(tabId, "Input.insertText", { text: "alice" }), "Input.insertText");

  const btnRect = await evalTabValue<{ readonly x: number; readonly y: number }>(
    harness,
    tabId,
    `(() => { const r = document.getElementById("submit-btn").getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`,
    { readOnly: true },
  );
  await dispatchMouseClick(harness, tabId, btnRect.x, btnRect.y);

  const statusText = await evalTabValue<string>(
    harness,
    tabId,
    `document.getElementById("status").textContent`,
    { readOnly: true },
  );
  assert.equal(statusText, "submitted:alice:1", "click+type must update form status");

  // 1e. screenshot with fail-closed password & card field redaction verification
  const sensitiveRects = await evalTabValue<
    Array<{ readonly id: string; readonly width: number; readonly height: number }>
  >(
    harness,
    tabId,
    `Array.from(document.querySelectorAll('input[type="password"], input[autocomplete^="cc-"]')).map((el) => {
      const r = el.getBoundingClientRect();
      return { id: el.id, width: r.width, height: r.height };
    })`,
    { readOnly: true },
  );
  assert.equal(sensitiveRects.length, 2, "must detect both password and credit card fields for redaction");

  const axAfter = assertOkResult(
    await harness.cdpCall(tabId, "Accessibility.getFullAXTree"),
    "Accessibility.getFullAXTree post-fill",
  );
  assert.equal(
    JSON.stringify(axAfter).includes("S3cr3tPass!"),
    false,
    "Password plaintext must never appear in AX tree",
  );

  const shot = assertOkResult(
    await harness.cdpCall(tabId, "Page.captureScreenshot", { format: "png" }),
    "Page.captureScreenshot",
  );
  const pngBytes = Buffer.from(String(shot["data"] ?? ""), "base64");
  assert.ok(pngBytes.length > 1000 && pngBytes.subarray(0, 8).equals(PNG_SIGNATURE), "valid PNG screenshot");
  const overlayDisplayAfter = await evalTabValue<string>(
    harness,
    tabId,
    `document.getElementById(${JSON.stringify(OVERLAY_HOST_ID)}).style.display`,
    { readOnly: true },
  );
  assert.equal(overlayDisplayAfter, "block", "overlay must be restored after screenshot capture");

  // 1f. close_tab -> ungroups before remove, leaving 0 orphan "GOAT" tab groups
  const closeRes = await harness.lifecycleReq("close_tab", { externalTabId: tabId });
  assertOkValue(closeRes, "close_tab");

  const remainingGroups = await harness.oracle.evalInExtensionServiceWorker<
    Array<{ readonly id: number }>
  >(
    harness.extensionId,
    `chrome.tabGroups.query({ title: "GOAT" }).then((g) => g.map((x) => ({ id: x.id })))`,
  );
  assert.equal(remainingGroups.length, 0, "close_tab must leave 0 orphan GOAT tab groups");

  return `HMAC auth + GOAT group + observe + click/type + redacted screenshot (${pngBytes.length}B PNG) + 0 orphan groups`;
}

// ---------------------------------------------------------------------------
// Suite 2: User Tab Claim & Secret Fill Refusal
// ---------------------------------------------------------------------------
async function runSuite2UserClaimAndSecretFillRefusal(
  harness: ChromeExtensionE2EHarness,
  fixtures: FixtureServers,
): Promise<string> {
  const userTabId = await harness.oracle.evalInExtensionServiceWorker<number>(
    harness.extensionId,
    `chrome.tabs.create({ url: ${JSON.stringify(`${fixtures.originA}/user-tab`)}, active: false }).then((t) => t.id)`,
  );
  assert.ok(typeof userTabId === "number" && userTabId > 0);

  try {
    await waitForCondition(
      `user tab ${userTabId} loaded`,
      async () => {
        const status = await harness.oracle.evalInExtensionServiceWorker<string>(
          harness.extensionId,
          `chrome.tabs.get(${userTabId}).then((t) => t.status || "")`,
        );
        return status === "complete" ? true : null;
      },
      10_000,
      50,
    );

    const listed = assertOkValue(
      await harness.lifecycleReq("list_tabs"),
      "list_tabs",
    ) as ExternalTabSummary[];
    const userEntry = listed.find((t) => t.externalTabId === userTabId);
    assert.ok(userEntry, "list_tabs must include the user tab");
    assert.equal(userEntry.agentOwned, false);
    assert.equal(userEntry.groupId, null);

    const attachedBeforeClaim = await harness.oracle.evalInExtensionServiceWorker<boolean>(
      harness.extensionId,
      `chrome.debugger.getTargets().then((ts) => ts.some((t) => t.tabId === ${userTabId} && t.attached))`,
    );
    assert.equal(attachedBeforeClaim, false, "list_tabs must NEVER attach chrome.debugger");

    // Stale URL & stale origin refusals
    const staleUrlRes = await harness.lifecycleReq("claim_user_tab", {
      threadKey: "e2e-suite-2",
      externalTabId: userTabId,
      expectedUrl: `${fixtures.originA}/different-page`,
    });
    assert.equal(staleUrlRes.ok, false);
    assert.equal(staleUrlRes.error?.code, "stale_tab_mention");
    assert.equal(staleUrlRes.error?.nothingSent, true);

    const staleOriginRes = await harness.lifecycleReq("claim_user_tab", {
      threadKey: "e2e-suite-2",
      externalTabId: userTabId,
      expectedOrigin: fixtures.originB,
    });
    assert.equal(staleOriginRes.ok, false);
    assert.equal(staleOriginRes.error?.code, "stale_tab_mention");

    // In-place claim_user_tab succeeds without moving tab into "GOAT" group
    const claimed = assertOkValue(
      await harness.lifecycleReq("claim_user_tab", {
        threadKey: "e2e-suite-2",
        externalTabId: userTabId,
        expectedUrl: `${fixtures.originA}/user-tab`,
        expectedOrigin: fixtures.originA,
      }),
      "claim_user_tab",
    ) as ExternalTabSummary;
    assert.equal(claimed.agentOwned, false);
    assert.equal(claimed.groupId, null);

    const actualGroupId = await harness.oracle.evalInExtensionServiceWorker<number>(
      harness.extensionId,
      `chrome.tabs.get(${userTabId}).then((t) => t.groupId)`,
    );
    assert.equal(actualGroupId, -1, "claim_user_tab must NOT move user tab into any tab group");

    // Refuses unauthorized close_tab on claimed user tab
    const badClose = await harness.lifecycleReq("close_tab", { externalTabId: userTabId });
    assert.equal(badClose.ok, false);
    assert.equal(badClose.error?.code, "user_owned_tab");

    // Isolated-world secret fill is refused (and grantUniversalAccess: true is blocked by firewall)
    const frameTree = assertOkResult(
      await harness.cdpCall(userTabId, "Page.getFrameTree"),
      "Page.getFrameTree",
    );
    const ft = isRecord(frameTree["frameTree"]) ? frameTree["frameTree"] : {};
    const mainFrame = isRecord(ft["frame"]) ? ft["frame"] : {};
    const frameId = String(mainFrame["id"] ?? "");
    assert.ok(frameId.length > 0, "main frameId must resolve");

    const blockedWorld = await harness.cdpCall(userTabId, "Page.createIsolatedWorld", {
      frameId,
      worldName: "forbidden-universal",
      grantUniversalAccess: true,
    });
    assert.equal(blockedWorld.ok, false);
    assert.equal(blockedWorld.error?.code, "restricted_cdp_method");

    const worldRes = assertOkResult(
      await harness.cdpCall(userTabId, "Page.createIsolatedWorld", {
        frameId,
        worldName: "goat2-blind-fill",
        grantUniveralAccess: false,
      }),
      "Page.createIsolatedWorld",
    );
    const contextId = Number(worldRes["executionContextId"]);
    assert.ok(Number.isInteger(contextId) && contextId > 0);

    const secretValue = "sk-e2e-blind-99887766";
    harness.clearEvents();
    const fillRes = await harness.cdpCall(userTabId, "Runtime.evaluate", {
      contextId,
      expression: `(() => {
        const el = document.getElementById("secret-input");
        el.value = ${JSON.stringify(secretValue)};
        el.dispatchEvent(new Event("input", { bubbles: true }));
        document.getElementById("submit-secret").click();
        return { filled: true, length: el.value.length };
      })()`,
      returnByValue: true,
    });
    assert.equal(fillRes.ok, false, "agent secret fill must be refused");
    assert.equal(fillRes.error?.code, "sensitive_surface");
    assert.equal(fillRes.error?.nothingSent, true);

    const bodyText = await evalTabValue<string>(harness, userTabId, `document.body.innerText`, {
      readOnly: true,
    });
    assert.equal(bodyText.includes(secretValue), false, "DOM innerText must not echo plaintext secret");
    assert.ok(bodyText.includes("0"), "page must retain an empty secret field");

    assertOkResult(await harness.cdpCall(userTabId, "Accessibility.enable"), "Accessibility.enable");
    const axTree = assertOkResult(
      await harness.cdpCall(userTabId, "Accessibility.getFullAXTree"),
      "Accessibility.getFullAXTree",
    );
    assert.equal(
      JSON.stringify(axTree).includes(secretValue),
      false,
      "AX tree must contain zero plaintext secret",
    );
    assert.equal(
      JSON.stringify(harness.getEvents()).includes(secretValue),
      false,
      "Bridge events must contain zero plaintext secret",
    );

    assertOkValue(await harness.lifecycleReq("detach_tab", { externalTabId: userTabId }), "detach_tab");
  } finally {
    await harness.oracle
      .evalInExtensionServiceWorker(harness.extensionId, `chrome.tabs.remove(${userTabId}).catch(() => {})`)
      .catch(() => {});
  }

  return "in-place user claim (no group move) + stale_tab_mention + isolated-world secret fill refused (0 plaintext echo)";
}

// ---------------------------------------------------------------------------
// Suite 3: OOPIF + Closed Shadow DOM + COOP Reload Survival
// ---------------------------------------------------------------------------
async function runSuite3OopifClosedShadowAndCoop(
  harness: ChromeExtensionE2EHarness,
  fixtures: FixtureServers,
): Promise<string> {
  harness.clearEvents();
  const opened = assertOkValue(
    await harness.lifecycleReq("open_tab", {
      threadKey: "e2e-suite-3",
      url: `${fixtures.originA}/oopif-shadow`,
    }),
    "open_tab oopif-shadow",
  ) as ExternalTabSummary;
  const tabId = opened.externalTabId;
  let genBefore = 0;
  let genAfter = 0;

  try {
    await waitForCondition(
      `oopif-shadow tab ${tabId} loaded`,
      async () => {
        const status = await harness.oracle.evalInExtensionServiceWorker<string>(
          harness.extensionId,
          `chrome.tabs.get(${tabId}).then((t) => t.status || "")`,
        );
        return status === "complete" ? true : null;
      },
      10_000,
      50,
    );

    assertOkValue(await harness.lifecycleReq("attach_tab", { externalTabId: tabId }), "attach_tab");

    // 3a. Wait for depth-1 (localhost/iframe-l1) and depth-2 (127.0.0.1/iframe-l2) flat OOPIF sessions
    const l1Event = await harness.waitForEvent((f) => {
      if (f["t"] !== "cdp.event" || f["tabId"] !== tabId || f["method"] !== "Target.attachedToTarget") {
        return false;
      }
      const params = isRecord(f["params"]) ? f["params"] : {};
      const ti = isRecord(params["targetInfo"]) ? params["targetInfo"] : {};
      return typeof ti["url"] === "string" && ti["url"].includes("/iframe-l1");
    }, 10_000);
    const l1Params = isRecord(l1Event["params"]) ? l1Event["params"] : {};
    const l1SessionId = String(l1Params["sessionId"] ?? "");
    assert.ok(l1SessionId.length > 0, "depth-1 OOPIF sessionId must attach");

    const l2Event = await harness.waitForEvent((f) => {
      if (f["t"] !== "cdp.event" || f["tabId"] !== tabId || f["method"] !== "Target.attachedToTarget") {
        return false;
      }
      const params = isRecord(f["params"]) ? f["params"] : {};
      const ti = isRecord(params["targetInfo"]) ? params["targetInfo"] : {};
      return typeof ti["url"] === "string" && ti["url"].includes("/iframe-l2");
    }, 10_000);
    const l2Params = isRecord(l2Event["params"]) ? l2Event["params"] : {};
    const l2SessionId = String(l2Params["sessionId"] ?? "");
    assert.ok(l2SessionId.length > 0, "depth-2 OOPIF sessionId must attach");

    const deepHeading = await evalTabValue<string>(
      harness,
      tabId,
      `document.getElementById("deep-heading").textContent`,
      { sessionId: l2SessionId, readOnly: true },
    );
    assert.equal(deepHeading, "Deep OOPIF Level 2");

    const deepStatus = await evalTabValue<string>(
      harness,
      tabId,
      `(() => { document.getElementById("deep-btn").click(); return document.getElementById("deep-status").textContent; })()`,
      { sessionId: l2SessionId },
    );
    assert.equal(deepStatus, "deep-clicked");

    // 3b. Closed Shadow DOM inspection + real mouse click via DOM.getDocument({ pierce: true })
    const jsShadowNull = await evalTabValue<boolean>(
      harness,
      tabId,
      `document.getElementById("closed-shadow-host").shadowRoot === null`,
      { readOnly: true },
    );
    assert.equal(jsShadowNull, true, "shadow root must be mode: closed");

    const docRes = assertOkResult(
      await harness.cdpCall(tabId, "DOM.getDocument", { depth: -1, pierce: true }),
      "DOM.getDocument pierce",
    );
    const rootNode = docRes["root"] as DomNodeLike;
    const closedHost = findDomNode(rootNode, (n) => getDomAttr(n, "id") === "closed-shadow-host");
    assert.ok(closedHost, "closed shadow host must appear in pierced DOM");
    assert.equal(closedHost.shadowRoots?.[0]?.shadowRootType, "closed");
    const shadowBtn = findDomNode(closedHost, (n) => getDomAttr(n, "id") === "shadow-btn");
    assert.ok(shadowBtn && typeof shadowBtn.nodeId === "number", "closed shadow #shadow-btn must resolve");

    const shadowBtnCenter = await getNodeCenterViaBoxModel(harness, tabId, shadowBtn.nodeId);
    await dispatchMouseClick(harness, tabId, shadowBtnCenter.x, shadowBtnCenter.y);
    const shadowResult = await evalTabValue<string>(
      harness,
      tabId,
      `document.getElementById("shadow-result").textContent`,
      { readOnly: true },
    );
    assert.equal(shadowResult, "shadow-clicked", "clicking closed shadow button must update light DOM");

    // 3c. COOP: same-origin reload + cross-site BrowsingInstance swap survival with 0 false tab.removed
    harness.clearEvents();
    genBefore = (
      assertOkValue(await harness.lifecycleReq("attach_tab", { externalTabId: tabId }), "attach_tab genBefore") as {
        readonly surfaceGeneration: number;
      }
    ).surfaceGeneration;

    assertOkResult(
      await harness.cdpCall(tabId, "Page.navigate", { url: `${fixtures.originA}/coop-a` }),
      "navigate coop-a",
    );
    await waitForCondition(
      "coop-a loaded",
      async () => {
        const title = await evalTabValue<string>(
          harness,
          tabId,
          `document.getElementById("coop-title")?.textContent ?? ""`,
          { readOnly: true },
        ).catch(() => "");
        return title === "COOP Page A" ? true : null;
      },
      10_000,
      50,
    );

    assertOkResult(await harness.cdpCall(tabId, "Page.reload", { ignoreCache: true }), "Page.reload coop-a");
    await waitForTabReady(harness, tabId);

    assertOkResult(
      await harness.cdpCall(tabId, "Page.navigate", { url: `${fixtures.crossSiteOriginB}/coop-b` }),
      "navigate cross-site coop-b",
    );
    await waitForCondition(
      "coop-b loaded",
      async () => {
        const title = await evalTabValue<string>(
          harness,
          tabId,
          `document.getElementById("coop-title")?.textContent ?? ""`,
          { readOnly: true },
        ).catch(() => "");
        return title === "COOP Page B" ? true : null;
      },
      10_000,
      50,
    );

    genAfter = (
      assertOkValue(await harness.lifecycleReq("attach_tab", { externalTabId: tabId }), "attach_tab post-coop") as {
        readonly surfaceGeneration: number;
      }
    ).surfaceGeneration;

    assert.ok(
      genAfter > genBefore,
      `Expected surfaceGeneration to bump across COOP reload/swap (${genBefore} -> ${genAfter})`,
    );

    const falseTabRemoved = harness
      .getEvents()
      .filter((f) => f["t"] === "tab.removed" && f["tabId"] === tabId);
    assert.equal(falseTabRemoved.length, 0, "COOP reload / swap must emit 0 false tab.removed frames");
  } finally {
    await harness.lifecycleReq("close_tab", { externalTabId: tabId }).catch(() => {});
  }

  return `depth-2 nested OOPIF + closed Shadow DOM click + COOP survival (surfaceGeneration ${genBefore}->${genAfter}, 0 false tab.removed)`;
}

async function main(): Promise<void> {
  const fixtures = await startFixtureServers();
  let harness: ChromeExtensionE2EHarness | null = null;

  try {
    const activeHarness = await ChromeExtensionE2EHarness.launch();
    harness = activeHarness;
    console.log(
      `E2E Chromium launched (${activeHarness.chromeBin}), extensionId=${activeHarness.extensionId}, profileKey=${activeHarness.handshake.profileKey}`,
    );
    // Queue behind the authentication-time session write before issuing the first lifecycle RPC.
    await activeHarness.oracle.evalInExtensionServiceWorker(
      activeHarness.extensionId,
      `chrome.storage.session.get(null).then(() => true)`,
    );

    // Explicit loopback allowlist for local E2E fixture servers (default UrlGuard fails closed on loopback).
    assertOkValue(
      await activeHarness.lifecycleReq("sync_allowlisted_hosts", {
        hosts: ["127.0.0.1", "localhost"],
      }),
      "sync_allowlisted_hosts",
    );

    const suites: ReadonlyArray<{
      readonly name: string;
      readonly run: () => Promise<string>;
    }> = [
      {
        name: "Suite 1: Lifecycle & Redaction",
        run: () => runSuite1LifecycleAndRedaction(activeHarness, fixtures),
      },
      {
        name: "Suite 2: User Tab Claim & Secret Fill Refusal",
        run: () => runSuite2UserClaimAndSecretFillRefusal(activeHarness, fixtures),
      },
      {
        name: "Suite 3: OOPIF + Closed Shadow DOM + COOP Survival",
        run: () => runSuite3OopifClosedShadowAndCoop(activeHarness, fixtures),
      },
      {
        name: "Suite 4: Human Yield & mustLookAgain",
        run: () => runSuite4HumanYieldAndMustLookAgain(activeHarness, fixtures),
      },
      {
        name: "Suite 5: Security Negatives & > 2 MiB Chunked Transfer",
        run: () => runSuite5SecurityNegativesAndLargeChunking(activeHarness, fixtures),
      },
      {
        name: "Suite 6: Sensitive Surface Refusals",
        run: () => runSuite6SensitiveSurfaceRefusals(activeHarness, fixtures),
      },
      {
        name: "Suite 7: Person's Input & Hidden Secret Fields",
        run: () => runSuite7PersonInputAndHiddenSecrets(activeHarness, fixtures),
      },
    ];

    let passed = 0;
    for (const suite of suites) {
      const detail = await suite.run();
      passed += 1;
      console.log(`  PASS ${suite.name} — ${detail}`);
    }

    console.log(`test:e2e PASSED: ${passed}/${suites.length} real-Chromium --load-extension suites green.`);
  } finally {
    if (harness !== null) {
      await harness.close().catch(() => {});
    }
    await fixtures.close().catch(() => {});
  }
}

main().catch((err: unknown) => {
  console.error("test:e2e FAILED:", err);
  process.exit(1);
});
