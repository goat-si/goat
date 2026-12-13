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
