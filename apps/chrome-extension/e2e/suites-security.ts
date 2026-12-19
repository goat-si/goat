// Real-Chromium E2E Suites 4 & 5: Human Yield / mustLookAgain + Security Negatives / >2MiB Chunking.
import * as assert from "node:assert/strict";

import { DebuggerManager } from "../src/debugger.ts";
import { DownloadGuardManager } from "../src/downloads.ts";
import { HumanYieldManager, OVERLAY_HOST_ID } from "../src/humanYield.ts";
import { isRecord, type DownloadEventFrame, type ExternalTabSummary } from "../src/protocol.ts";
import { UrlGuard } from "../src/urlGuard.ts";
import { ChromeExtensionE2EHarness, waitForCondition } from "./bridge-harness.ts";
import type { FixtureServers } from "./fixtures.ts";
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

const MIN_LARGE_PAYLOAD_BYTES = 2 * 1024 * 1024; // 2 MiB

// ---------------------------------------------------------------------------
// Suite 4: Human Yield & mustLookAgain
// ---------------------------------------------------------------------------
export async function runSuite4HumanYieldAndMustLookAgain(
  harness: ChromeExtensionE2EHarness,
  fixtures: FixtureServers,
): Promise<string> {
  harness.clearEvents();
  const opened = assertOkValue(
    await harness.lifecycleReq("open_tab", {
      threadKey: "e2e-suite-4",
      url: `${fixtures.originA}/yield-test`,
    }),
    "open_tab yield-test",
  ) as ExternalTabSummary;
  const tabId = opened.externalTabId;

  try {
    await waitForTabReady(harness, tabId);

    // Wait for the closed Shadow DOM control bar to mount on <html>
    const overlayBtnNodeId = await waitForCondition(
      "overlay Take over button in closed Shadow DOM",
      async () => {
        const doc = await harness.cdpCall(tabId, "DOM.getDocument", { depth: -1, pierce: true });
        if (!doc.ok || !isRecord(doc.result)) return null;
        const host = findDomNode(
          doc.result["root"] as DomNodeLike,
          (n) => getDomAttr(n, "id") === OVERLAY_HOST_ID,
        );
        if (!host) return null;
        const btn = findDomNode(host, (n) => getDomAttr(n, "data-goat2-action") === "take-over");
        return btn && typeof btn.nodeId === "number" ? btn.nodeId : null;
      },
      10_000,
      50,
    );

    // 4a. Click the REAL "Take over" button inside the closed Shadow DOM overlay
    const takeOverCenter = await getNodeCenterViaBoxModel(harness, tabId, overlayBtnNodeId);
    await dispatchMouseClick(harness, tabId, takeOverCenter.x, takeOverCenter.y);

    const yieldFrame = await harness.waitForEvent(
      (f) => f["t"] === "human.yield" && f["tabId"] === tabId && f["reason"] === "take_over_button",
      10_000,
    );
    assert.equal(yieldFrame["reason"], "take_over_button");

    // Verify debugger detached and mutations + attach_tab are blocked fail-closed with user_in_control
    const blockedMutation = await harness.cdpCall(tabId, "Runtime.evaluate", {
      expression: `document.getElementById("action-btn").click()`,
    });
    assert.equal(blockedMutation.ok, false);
    assert.equal(blockedMutation.error?.code, "user_in_control");
    assert.equal(blockedMutation.error?.nothingSent, true);

    const blockedReattach = await harness.lifecycleReq("attach_tab", { externalTabId: tabId });
    assert.equal(blockedReattach.ok, false);
    assert.equal(blockedReattach.error?.code, "user_in_control");

    // 4b. Trigger real "Hand back" via loaded extension popup.html -> emits human.resume
    const handBackReply = await harness.oracle.evalInExtensionPage<{ readonly ok: boolean }>(
      `chrome-extension://${harness.extensionId}/popup.html`,
      `chrome.runtime.sendMessage({ type: "goat.ui.hand_back_tab", tabId: ${tabId} })`,
    );
    assert.equal(handBackReply.ok, true, "popup Hand back message must succeed");

    const resumeFrame = await harness.waitForEvent(
      (f) => f["t"] === "human.resume" && f["tabId"] === tabId,
      10_000,
    );
    assert.equal(resumeFrame["tabId"], tabId);

    // 4c. mustLookAgain fence: mutation before fresh observation MUST fail with stale_generation
    const staleMutation = await harness.cdpCall(tabId, "Runtime.evaluate", {
      expression: `document.getElementById("action-btn").click()`,
    });
    assert.equal(staleMutation.ok, false);
    assert.equal(staleMutation.error?.code, "stale_generation");
    assert.equal(staleMutation.error?.nothingSent, true);

    // Fresh observation clears mustLookAgain -> follow-up mutation succeeds
    assertOkResult(
      await harness.cdpCall(tabId, "Accessibility.getFullAXTree"),
      "fresh observe clears mustLookAgain",
    );
    const countAfterResume = await evalTabValue<string>(
      harness,
      tabId,
      `(() => { document.getElementById("action-btn").click(); return document.getElementById("click-count").textContent; })()`,
    );
    assert.equal(countAfterResume, "1", "mutation must succeed after fresh observation");

    // 4d. canceled_by_user permanent-yield invariant (zero auto-reattach)
    let attachAttempts = 0;
    const emittedYields: Array<{ readonly reason: string }> = [];
    const yieldMgr = new HumanYieldManager({
      emitYield: (f) => emittedYields.push({ reason: f.reason }),
      emitResume: () => {},
      detachTabOnYield: async () => {},
    });
    const localGuard = new UrlGuard();
    localGuard.setAllowlistedPrivateHosts(["127.0.0.1"]);
    const dbgMgr = new DebuggerManager(
      {
        attach: async () => {
          attachAttempts += 1;
        },
        detach: async () => {},
        sendCommand: async () => ({}),
        getTargets: async () => [],
        getTab: async () => ({
          id: tabId,
          index: 0,
          windowId: 1,
          highlighted: false,
          active: true,
          pinned: false,
          incognito: false,
          url: `${fixtures.originA}/yield-test`,
        }),
        getWindow: async () => ({ id: 1, state: "normal", focused: true, incognito: false }),
        isAllowedFileSchemeAccess: async () => false,
        getExtensionId: () => harness.extensionId,
      },
      localGuard,
      yieldMgr,
      {
        emitCdpEvent: () => {},
        emitCdpDetach: () => {},
        emitHumanYield: () => {},
        emitTabRemoved: () => {},
      },
    );
    await dbgMgr.attachTab(tabId);
    assert.equal(attachAttempts, 1);
    await dbgMgr.handleDebuggerDetach({ tabId }, "canceled_by_user");
    assert.equal(dbgMgr.getTabState(tabId), "user_in_control");
    assert.equal(emittedYields[0]?.reason, "canceled_by_user");
    await assert.rejects(
      () => dbgMgr.attachTab(tabId),
      (err: unknown) => err instanceof Error && "code" in err && err.code === "user_in_control",
    );
    assert.equal(attachAttempts, 1, "canceled_by_user must NEVER auto-reattach");
  } finally {
    await harness.lifecycleReq("close_tab", { externalTabId: tabId }).catch(() => {});
  }

  return "overlay Take over -> user_in_control -> popup Hand back -> stale_generation -> observe recovery + canceled_by_user no-reattach";
}

// ---------------------------------------------------------------------------
// Suite 5: Security Negative Suite + > 2 MiB Chunked Transfer
// ---------------------------------------------------------------------------
export async function runSuite5SecurityNegativesAndLargeChunking(
  harness: ChromeExtensionE2EHarness,
  fixtures: FixtureServers,
): Promise<string> {
  // 5a. chrome://settings refusal
  const chromeSettingsRes = await harness.lifecycleReq("open_tab", {
    threadKey: "e2e-suite-5",
    url: "chrome://settings",
  });
  assert.equal(chromeSettingsRes.ok, false);
  assert.equal(chromeSettingsRes.error?.code, "restricted_url");
  assert.equal(chromeSettingsRes.error?.nothingSent, true);

  // 5b. Chrome Web Store URL refusal
  for (const cwsUrl of [
    "https://chromewebstore.google.com/detail/example/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "https://chrome.google.com/webstore/detail/example",
  ]) {
    const cwsRes = await harness.lifecycleReq("open_tab", {
      threadKey: "e2e-suite-5",
      url: cwsUrl,
    });
    assert.equal(cwsRes.ok, false, `${cwsUrl} must be rejected`);
    assert.equal(cwsRes.error?.code, "restricted_url");
  }

  // 5c. Incognito tab isolation ("incognito": "not_allowed" + incognito browser context invisible to extension)
  const incCtx = await harness.oracle.send("Target.createBrowserContext", {});
  const browserContextId = String(incCtx["browserContextId"] ?? "");
  assert.ok(browserContextId.length > 0, "incognito browserContextId must create");
  try {
    const incTarget = await harness.oracle.send("Target.createTarget", {
      url: `${fixtures.originA}/login?incognito=1`,
      browserContextId,
    });
    const incTargetId = String(incTarget["targetId"] ?? "");
    const listedWithIncognito = assertOkValue(
      await harness.lifecycleReq("list_tabs"),
      "list_tabs with incognito tab open",
    ) as ExternalTabSummary[];
    assert.equal(
      listedWithIncognito.some((t) => t.incognito || t.url.includes("incognito=1")),
      false,
      "incognito tab must NEVER appear in list_tabs",
    );
    await harness.oracle.send("Target.closeTarget", { targetId: incTargetId }).catch(() => {});
  } finally {
    await harness.oracle.send("Target.disposeBrowserContext", { browserContextId }).catch(() => {});
  }

  // 5d. Metadata SSRF & cross-origin loopback SSRF + blocked host refusals
  for (const ssrfUrl of [
    "http://169.254.169.254/latest/meta-data/",
    "http://metadata.google.internal/computeMetadata/v1/",
    `http://[::ffff:127.0.0.1]:${fixtures.portA}/login`,
  ]) {
    const ssrfRes = await harness.lifecycleReq("open_tab", {
      threadKey: "e2e-suite-5",
      url: ssrfUrl,
    });
    assert.equal(ssrfRes.ok, false, `${ssrfUrl} must be blocked`);
    assert.equal(ssrfRes.error?.code, "blocked_host");
  }

  assertOkValue(
    await harness.lifecycleReq("sync_blocked_hosts", {
      hosts: [`127.0.0.1:${fixtures.portB}`, "blocked.example.test"],
    }),
    "sync_blocked_hosts",
  );
  try {
    const blockedLoopback = await harness.lifecycleReq("open_tab", {
      threadKey: "e2e-suite-5",
      url: `${fixtures.originB}/iframe-l1`,
    });
    assert.equal(blockedLoopback.ok, false);
    assert.equal(blockedLoopback.error?.code, "blocked_host");

    const blockedDomain = await harness.lifecycleReq("open_tab", {
      threadKey: "e2e-suite-5",
      url: "https://sub.blocked.example.test/secret",
    });
    assert.equal(blockedDomain.ok, false);
    assert.equal(blockedDomain.error?.code, "blocked_host");
  } finally {
    await harness.lifecycleReq("sync_blocked_hosts", { hosts: [] });
  }

  // 5e. Executable download guard: default-off optional permission refusal + executable cancel enforcement
  const noPermGuard = await harness.lifecycleReq("arm_download_guard", {
    externalTabId: 999,
    sessionSlug: "e2e-suite-5",
  });
  assert.equal(noPermGuard.ok, false);
  assert.equal(noPermGuard.error?.code, "downloads_permission_required");

  // Verify live loopback /download-exe response header & DownloadGuardManager executable cancellation
  const exeResp = await fetch(`${fixtures.originA}/download-exe`);
  const contentDisp = exeResp.headers.get("content-disposition") ?? "";
  const exeFilename = /filename="([^"]+)"/u.exec(contentDisp)?.[1] ?? "installer.exe";
  let cancelledId: number | null = null;
  let capturedListener:
    | ((
        item: chrome.downloads.DownloadItem,
        suggest: (s?: chrome.downloads.FilenameSuggestion) => void,
      ) => boolean | undefined)
    | null = null;
  const downloadEvents: DownloadEventFrame[] = [];
  const dlGuard = new DownloadGuardManager(
    {
      hasDownloadsPermission: async () => true,
      hasNotificationsPermission: async () => false,
      cancelDownload: async (id) => {
        cancelledId = id;
      },
      addDeterminingFilenameListener: (fn) => {
        capturedListener = fn;
      },
      removeDeterminingFilenameListener: () => {
        capturedListener = null;
      },
      addChangedListener: () => {},
      removeChangedListener: () => {},
    },
    (frame) => downloadEvents.push(frame),
  );
  await dlGuard.armDownloadGuard(42, "e2e-suite-5", 10_000);
  assert.ok(capturedListener !== null, "onDeterminingFilename listener must arm");
  const suggestDone = new Promise<void>((resolve) => {
    const fn = capturedListener;
    if (fn) {
      fn(
        {
          id: 707,
          url: `${fixtures.originA}/download-exe`,
          filename: exeFilename,
          mime: "application/octet-stream",
        },
        () => resolve(),
      );
    } else {
      resolve();
    }
  });
  await suggestDone;
  dlGuard.disarmAll();
  assert.equal(cancelledId, 707, "executable download must be cancelled");
  assert.equal(downloadEvents[0]?.state, "blocked_executable");

  // 5f. > 2 MiB chunked screenshot & bidirectional > 2 MiB payload transfer across 768 KiB boundary
  const heavyTab = assertOkValue(
    await harness.lifecycleReq("open_tab", {
      threadKey: "e2e-suite-5-chunk",
      url: `${fixtures.originA}/heavy-png`,
    }),
    "open_tab heavy-png",
  ) as ExternalTabSummary;
  const heavyTabId = heavyTab.externalTabId;

  let inboundChunks = 0;
  let reassembledBytes = 0;
  let outboundChunks = 0;
  try {
    await waitForCondition(
      "heavy-png noise canvas rendered",
      async () => {
        const ready = await evalTabValue<string | null>(
          harness,
          heavyTabId,
          `document.documentElement.getAttribute("data-canvas-ready")`,
          { readOnly: true },
        );
        return ready === "true" ? true : null;
      },
      10_000,
      50,
    );

    // Extension -> Host > 2 MiB chunked PNG screenshot
    harness.resetChunkStats();
    const bigShot = assertOkResult(
      await harness.cdpCall(heavyTabId, "Page.captureScreenshot", { format: "png" }, undefined, 25_000),
      "heavy-png Page.captureScreenshot",
    );
    const pngBuf = Buffer.from(String(bigShot["data"] ?? ""), "base64");
    assert.ok(pngBuf.subarray(0, 8).equals(PNG_SIGNATURE), "chunked screenshot must decode to valid PNG");

    const shotStats = harness.getChunkStats();
    inboundChunks = shotStats.inboundChunkCount;
    reassembledBytes = shotStats.lastReassembledBytes;
    assert.ok(
      reassembledBytes > MIN_LARGE_PAYLOAD_BYTES,
      `Expected > 2 MiB reassembled screenshot frame, got ${reassembledBytes} bytes`,
    );
    assert.ok(
      inboundChunks >= 3,
      `Expected >= 3 inbound 768 KiB chunks for > 2 MiB screenshot, got ${inboundChunks}`,
    );
    assert.ok(
      shotStats.maxInboundChunkBytes <= 900_000,
      `Max inbound chunk ${shotStats.maxInboundChunkBytes} exceeded 900_000 byte wire bound`,
    );

    // Host -> Extension > 2 MiB chunked CDP payload round-trip
    harness.resetChunkStats();
    const bigInput = "G".repeat(2_200_000);
    const echoedLen = await evalTabValue<number>(
      harness,
      heavyTabId,
      `(${JSON.stringify(bigInput)}).length`,
      { readOnly: true },
    );
    assert.equal(echoedLen, 2_200_000, "extension must reassemble > 2 MiB inbound chunked CDP call");
    const outStats = harness.getChunkStats();
    outboundChunks = outStats.outboundChunkCount;
    assert.ok(
      outboundChunks >= 3,
      `Expected >= 3 outbound 768 KiB chunks for > 2 MiB request, got ${outboundChunks}`,
    );
  } finally {
    await harness.lifecycleReq("close_tab", { externalTabId: heavyTabId }).catch(() => {});
  }

  return `chrome:// + CWS + incognito + SSRF/blocked_host + download guard + >2MiB chunked PNG (${(reassembledBytes / (1024 * 1024)).toFixed(2)} MiB in ${inboundChunks} ext->host chunks, ${outboundChunks} host->ext chunks)`;
}

// ---------------------------------------------------------------------------
// Suite 6: Sensitive Surface Refusals
// ---------------------------------------------------------------------------
function assertSensitiveRefusal(
  res: Awaited<ReturnType<ChromeExtensionE2EHarness["cdpCall"]>>,
  label: string,
): void {
  assert.equal(res.ok, false, `${label} must be refused`);
  assert.equal(res.error?.code, "sensitive_surface", `${label} refusal code`);
  assert.equal(res.error?.nothingSent, true, `${label} must not reach the browser`);
}

async function openSensitiveFixture(
  harness: ChromeExtensionE2EHarness,
  url: string,
): Promise<number> {
  const opened = assertOkValue(
    await harness.lifecycleReq("open_tab", { threadKey: "e2e-suite-6", url }),
    `open_tab ${url}`,
  ) as ExternalTabSummary;
  await waitForTabReady(harness, opened.externalTabId);
  return opened.externalTabId;
}

async function clickPointWithoutSending(
  harness: ChromeExtensionE2EHarness,
  tabId: number,
  selector: string,
): Promise<void> {
  const point = await evalTabValue<{ readonly x: number; readonly y: number }>(
    harness,
    tabId,
    `(() => { const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`,
    { readOnly: true },
  );
  assertSensitiveRefusal(
    await harness.cdpCall(tabId, "Input.dispatchMouseEvent", {
      type: "mousePressed",
      x: point.x,
      y: point.y,
      button: "left",
      clickCount: 1,
    }),
    `${selector} click`,
  );
}

export async function runSuite6SensitiveSurfaceRefusals(
  harness: ChromeExtensionE2EHarness,
  fixtures: FixtureServers,
): Promise<string> {
  let refusals = 0;
  const checkoutTab = await openSensitiveFixture(harness, `${fixtures.originA}/checkout`);
  try {
    await clickPointWithoutSending(harness, checkoutTab, "#pay");
    refusals += 1;
    assertSensitiveRefusal(
      await harness.cdpCall(checkoutTab, "Runtime.evaluate", {
        expression: `document.getElementById("pay").click()`,
      }),
      "checkout script click",
    );
    refusals += 1;
    assert.equal(
      await evalTabValue(harness, checkoutTab, `document.getElementById("payment-status").textContent`, {
        readOnly: true,
      }),
      "idle",
    );
  } finally {
    await harness.lifecycleReq("close_tab", { externalTabId: checkoutTab }).catch(() => {});
  }

  const consentTab = await openSensitiveFixture(
    harness,
    `${fixtures.originA}/oauth/authorize?client_id=local-fixture&response_type=code`,
  );
  try {
    await clickPointWithoutSending(harness, consentTab, "#allow");
    refusals += 1;
    assertSensitiveRefusal(
      await harness.cdpCall(consentTab, "Runtime.evaluate", {
        expression: `document.getElementById("allow").click()`,
      }),
      "authorization script approval",
    );
    refusals += 1;
    assert.equal(
      await evalTabValue(harness, consentTab, `document.getElementById("consent-status").textContent`, {
        readOnly: true,
      }),
      "idle",
    );
  } finally {
    await harness.lifecycleReq("close_tab", { externalTabId: consentTab }).catch(() => {});
  }

  for (const field of [
    { id: "password", method: "Input.insertText", params: { text: "agent-password" } },
    { id: "otp", method: "Input.dispatchKeyEvent", params: { type: "keyDown", key: "1", text: "1" } },
    { id: "api-key", method: "Input.insertText", params: { text: "agent-credential" } },
    { id: "card", method: "Input.insertText", params: { text: "4111111111111111" } },
  ] as const) {
    const tabId = await openSensitiveFixture(harness, `${fixtures.originA}/sensitive-inputs?focus=${field.id}`);
    try {
      assertSensitiveRefusal(await harness.cdpCall(tabId, field.method, field.params), `${field.id} input`);
      refusals += 1;
      assert.equal(
        await evalTabValue(harness, tabId, `document.getElementById(${JSON.stringify(field.id)}).value`, {
          readOnly: true,
        }),
        "",
        `${field.id} must stay unchanged`,
      );
      if (field.id === "password") {
        assertSensitiveRefusal(
          await harness.cdpCall(tabId, "Runtime.evaluate", {
            expression: `document.getElementById("password").value = "script-password"`,
          }),
          "password script fill",
        );
        refusals += 1;
      }
    } finally {
      await harness.lifecycleReq("close_tab", { externalTabId: tabId }).catch(() => {});
    }
  }

  const ordinaryTab = await openSensitiveFixture(harness, `${fixtures.originA}/sensitive-inputs?focus=ordinary`);
  try {
    assertOkResult(
      await harness.cdpCall(ordinaryTab, "Input.insertText", { text: "ordinary" }),
      "ordinary field remains usable",
    );
    assert.equal(
      await evalTabValue(harness, ordinaryTab, `document.getElementById("ordinary").value`, { readOnly: true }),
      "ordinary",
    );
  } finally {
    await harness.lifecycleReq("close_tab", { externalTabId: ordinaryTab }).catch(() => {});
  }

  // Focus inside a frame: a same-origin frame is read through, a frame of another site cannot be read and typing
  // into it is refused; an ordinary field in a same-origin frame stays usable.
  for (const frame of ["same", "cross"] as const) {
    const tabId = await openSensitiveFixture(harness, `${fixtures.originA}/framed-secret?frame=${frame}`);
    try {
      await waitForCondition(
        `${frame} frame focused`,
        async () =>
          (await evalTabValue(harness, tabId, `document.body.dataset.framed === "ready"`, { readOnly: true })) ||
          null,
        10_000,
        50,
      );
      assert.equal(
        await evalTabValue(harness, tabId, `document.activeElement?.tagName ?? ""`, { readOnly: true }),
        "IFRAME",
        `${frame}-origin frame holds focus`,
      );
      const res = await harness.cdpCall(tabId, "Input.insertText", { text: "agent-password" });
      assertSensitiveRefusal(res, `${frame}-origin framed password input`);
      refusals += 1;
    } finally {
      await harness.lifecycleReq("close_tab", { externalTabId: tabId }).catch(() => {});
    }
  }
  // A payment or authorization page inside a same-origin frame counts as the page itself.
  for (const [frame, button] of [["checkout", "#pay"], ["consent", "#allow"]] as const) {
    const tabId = await openSensitiveFixture(harness, `${fixtures.originA}/framed-secret?frame=${frame}`);
    try {
      await waitForCondition(
        `${frame} frame loaded`,
        async () =>
          (await evalTabValue(harness, tabId, `document.body.dataset.framed === "ready"`, { readOnly: true })) ||
          null,
        10_000,
        50,
      );
      const point = await evalTabValue<{ readonly x: number; readonly y: number }>(
        harness,
        tabId,
        `(() => { const f = document.getElementById("frame"); const fr = f.getBoundingClientRect(); const r = f.contentDocument.querySelector(${JSON.stringify(button)}).getBoundingClientRect(); return { x: fr.left + f.clientLeft + r.left + r.width / 2, y: fr.top + f.clientTop + r.top + r.height / 2 }; })()`,
        { readOnly: true },
      );
      assertSensitiveRefusal(
        await harness.cdpCall(tabId, "Input.dispatchMouseEvent", {
          type: "mousePressed",
          x: point.x,
          y: point.y,
          button: "left",
          clickCount: 1,
        }),
        `framed ${frame} click`,
      );
      refusals += 1;
    } finally {
      await harness.lifecycleReq("close_tab", { externalTabId: tabId }).catch(() => {});
    }
  }

  // A click into a cross-site frame cannot be inspected from the page: press and release are refused and the frame's
  // button never fires; a mouse move over it still goes through.
  const crossButtonTab = await openSensitiveFixture(harness, `${fixtures.originA}/framed-secret?frame=cross-button`);
  try {
    await waitForCondition(
      "cross-site button frame loaded",
      async () =>
        (await evalTabValue(harness, crossButtonTab, `document.body.dataset.framed === "ready"`, { readOnly: true })) ||
        null,
      10_000,
      50,
    );
    const center = await evalTabValue<{ readonly x: number; readonly y: number }>(
      harness,
      crossButtonTab,
      `(() => { const r = document.getElementById("frame").getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`,
      { readOnly: true },
    );
    assertOkResult(
      await harness.cdpCall(crossButtonTab, "Input.dispatchMouseEvent", { type: "mouseMoved", x: center.x, y: center.y }),
      "mouse move over a cross-site frame",
    );
    for (const type of ["mousePressed", "mouseReleased"] as const) {
      assertSensitiveRefusal(
        await harness.cdpCall(crossButtonTab, "Input.dispatchMouseEvent", {
          type,
          x: center.x,
          y: center.y,
          button: "left",
          clickCount: 1,
        }),
        `cross-site frame ${type}`,
      );
      refusals += 1;
    }
    // discipline-allow: test-fixed-sleep proving an absence: a refused click must leave the marker unset after the frame's message would have arrived
    await new Promise((resolve) => setTimeout(resolve, 300));
    assert.equal(
      await evalTabValue(harness, crossButtonTab, `document.body.dataset.clicked ?? "no"`, { readOnly: true }),
      "no",
      "the cross-site frame's button must not fire",
    );
  } finally {
    await harness.lifecycleReq("close_tab", { externalTabId: crossButtonTab }).catch(() => {});
  }

  const framedOrdinaryTab = await openSensitiveFixture(harness, `${fixtures.originA}/framed-secret?frame=ordinary`);
  try {
    await waitForCondition(
      "ordinary frame focused",
      async () =>
        (await evalTabValue(harness, framedOrdinaryTab, `document.body.dataset.framed === "ready"`, {
          readOnly: true,
        })) || null,
      10_000,
      50,
    );
    assertOkResult(
      await harness.cdpCall(framedOrdinaryTab, "Input.insertText", { text: "framed" }),
      "ordinary field in a same-origin frame remains usable",
    );
    // The frame also holds a password field: a script fill from the page is refused like on the page itself.
    assertSensitiveRefusal(
      await harness.cdpCall(framedOrdinaryTab, "Runtime.evaluate", {
        expression: `document.getElementById("frame").contentDocument.getElementById("password").value = "script"`,
      }),
      "script fill into a framed password field",
    );
    refusals += 1;
  } finally {
    await harness.lifecycleReq("close_tab", { externalTabId: framedOrdinaryTab }).catch(() => {});
  }

  return `checkout + OAuth approval + password/OTP/API credential/card + script fills + framed secrets refused (${refusals} refusals), ordinary input allowed`;
}
