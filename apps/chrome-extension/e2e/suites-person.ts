// Real-Chromium E2E Suite 7: what counts as the person's input, and secret fields the page hides in shadow roots, behind
// Korean labels or behind changed DOM functions.
import * as assert from "node:assert/strict";

import { AGENT_INPUT_ECHO_MS, OVERLAY_HOST_ID } from "../src/humanYield.ts";
import { isRecord, type ExternalTabSummary } from "../src/protocol.ts";
import { waitForCondition, type ChromeExtensionE2EHarness } from "./bridge-harness.ts";
import type { FixtureServers } from "./fixtures.ts";
import {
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

const read = <T>(harness: ChromeExtensionE2EHarness, tabId: number, expression: string) =>
  evalTabValue<T>(harness, tabId, expression, { readOnly: true });

async function openTab(harness: ChromeExtensionE2EHarness, url: string): Promise<number> {
  const opened = assertOkValue(await harness.lifecycleReq("open_tab", { threadKey: "e2e-suite-7", url }), `open_tab ${url}`) as ExternalTabSummary;
  await waitForTabReady(harness, opened.externalTabId);
  return opened.externalTabId;
}

/** Input the extension does not know about, as a person's: sent over the browser's own connection. */
async function personAt(harness: ChromeExtensionE2EHarness, url: string) {
  const { targetInfos } = await harness.oracle.send("Target.getTargets");
  const target = Array.isArray(targetInfos) ? targetInfos.find((info) => isRecord(info) && info["type"] === "page" && info["url"] === url) : undefined;
  assert.ok(isRecord(target), `page target ${url}`);
  const { sessionId } = await harness.oracle.send("Target.attachToTarget", { targetId: target["targetId"], flatten: true });
  return {
    send: (method: string, params: Record<string, unknown>) => harness.oracle.send(method, params, String(sessionId)),
    leave: () => harness.oracle.send("Target.detachFromTarget", { sessionId }).catch(() => {}),
  };
}

async function runPersonInput(harness: ChromeExtensionE2EHarness, fixtures: FixtureServers): Promise<void> {
  const url = `${fixtures.originA}/yield-test?suite=7`;
  const yieldOf = (tabId: number) => (frame: Record<string, unknown>) => frame["t"] === "human.yield" && frame["tabId"] === tabId;
  const watching = async (tabId: number) => {
    await waitForCondition("control bar", async () => (await read(harness, tabId, `Boolean(document.getElementById(${JSON.stringify(OVERLAY_HOST_ID)}))`)) || null, 10_000, 50);
    return read<{ x: number; y: number }>(
      harness,
      tabId,
      `(() => { const r = document.getElementById("action-btn").getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`,
    );
  };

  harness.clearEvents();
  const tabId = await openTab(harness, url);
  const button = await watching(tabId);
  const person = await personAt(harness, url);
  try {
    await person.send("Runtime.evaluate", { expression: `window.addEventListener("wheel", () => { document.body.dataset.wheel = "yes"; })` });
    for (let i = 0; i < 5; i += 1) await dispatchMouseClick(harness, tabId, button.x, button.y);
    for (const type of ["keyDown", "keyUp"]) {
      assertOkResult(await harness.cdpCall(tabId, "Input.dispatchKeyEvent", { type, key: "Shift", code: "ShiftLeft" }), type);
    }
    await person.send("Input.dispatchMouseEvent", { type: "mouseWheel", x: 200, y: 200, deltaX: 0, deltaY: 120 });
    await waitForCondition("the wheel event on the page", async () => (await read(harness, tabId, `document.body.dataset.wheel === "yes"`)) || null, 10_000, 50);
    await dispatchMouseClick(harness, tabId, button.x, button.y);
    assert.equal(await read(harness, tabId, `document.getElementById("click-count").textContent`), "6");
    // Right after the agent's click: a key is the person's, whatever the grace time.
    await person.send("Input.dispatchKeyEvent", { type: "keyDown", key: "a", code: "KeyA" });
    const yielded = await harness.waitForEvent(yieldOf(tabId), 10_000);
    assert.equal(yielded["reason"], "trusted_click");
  } finally {
    await person.leave();
    await harness.lifecycleReq("close_tab", { externalTabId: tabId }).catch(() => {});
  }

  harness.clearEvents();
  const clicked = await openTab(harness, url);
  const again = await watching(clicked);
  const clicking = await personAt(harness, url);
  try {
    await dispatchMouseClick(harness, clicked, again.x, again.y);
    // discipline-allow: test-fixed-sleep the agent's own press must have expired before the person's press at the same point
    await new Promise((resolve) => setTimeout(resolve, AGENT_INPUT_ECHO_MS + 50));
    await clicking.send("Input.dispatchMouseEvent", { type: "mousePressed", x: again.x, y: again.y, button: "left", clickCount: 1 });
    assert.equal((await harness.waitForEvent(yieldOf(clicked), 10_000))["reason"], "trusted_click");
  } finally {
    await clicking.leave();
    await harness.lifecycleReq("close_tab", { externalTabId: clicked }).catch(() => {});
  }
}

/** The person presses the real Take over button, which sits in a closed shadow root. */
async function runTakeOver(harness: ChromeExtensionE2EHarness, fixtures: FixtureServers): Promise<void> {
  const url = `${fixtures.originA}/yield-test?suite=7-take-over`;
  harness.clearEvents();
  const tabId = await openTab(harness, url);
  const button = await waitForCondition("Take over button", async () => {
    const doc = await harness.cdpCall(tabId, "DOM.getDocument", { depth: -1, pierce: true });
    if (!doc.ok || !isRecord(doc.result)) return null;
    return findDomNode(doc.result["root"] as DomNodeLike, (node) => getDomAttr(node, "data-goat2-action") === "take-over")?.nodeId ?? null;
  }, 10_000, 50);
  const point = await getNodeCenterViaBoxModel(harness, tabId, button);
  const person = await personAt(harness, url);
  try {
    for (const type of ["mousePressed", "mouseReleased"]) {
      await person.send("Input.dispatchMouseEvent", { type, ...point, button: "left", clickCount: 1 });
    }
    const yielded = await harness.waitForEvent((frame) => frame["t"] === "human.yield" && frame["tabId"] === tabId, 10_000);
    assert.equal(yielded["reason"], "take_over_button");
  } finally {
    await person.leave();
    await harness.lifecycleReq("close_tab", { externalTabId: tabId }).catch(() => {});
  }
}

async function runHiddenSecretFields(harness: ChromeExtensionE2EHarness, fixtures: FixtureServers): Promise<number> {
  let refusals = 0;
  const refused = (res: Awaited<ReturnType<ChromeExtensionE2EHarness["cdpCall"]>>, label: string) => {
    assert.equal(res.ok, false, `${label} must be refused`);
    assert.deepEqual([res.error?.code, res.error?.nothingSent], ["sensitive_surface", true], label);
    refusals += 1;
  };
  for (const field of ["password", "korean", "passcode", "dots", "ordinary"]) {
    for (const tampered of [false, true]) {
      const label = `${field}${tampered ? " on a page with changed DOM functions" : ""}`;
      const tabId = await openTab(harness, `${fixtures.originA}/shadow-field?field=${field}${tampered ? "&tampered=1" : ""}`);
      try {
        const point = await read<{ x: number; y: number }>(harness, tabId, "window.fieldPoint");
        const press = { type: "mousePressed", ...point, button: "left", clickCount: 1 };
        const typed = await harness.cdpCall(tabId, "Input.insertText", { text: "typed" });
        const pressed = await harness.cdpCall(tabId, "Input.dispatchMouseEvent", press);
        const filled = await harness.cdpCall(tabId, "Runtime.evaluate", { expression: "window.field.value += '+script'" });
        if (field === "ordinary") {
          for (const res of [typed, pressed, filled]) assertOkResult(res, label);
        } else {
          for (const res of [typed, pressed, filled]) refused(res, label);
        }
        assert.equal(await read(harness, tabId, "window.field.value"), field === "ordinary" ? "typed+script" : "", label);
      } finally {
        await harness.lifecycleReq("close_tab", { externalTabId: tabId }).catch(() => {});
      }
    }
  }
  return refusals;
}

export async function runSuite7PersonInputAndHiddenSecrets(harness: ChromeExtensionE2EHarness, fixtures: FixtureServers): Promise<string> {
  await runPersonInput(harness, fixtures);
  await runTakeOver(harness, fixtures);
  const refusals = await runHiddenSecretFields(harness, fixtures);
  return `agent clicks and a person's scrolling keep control, a person's key, press and Take over click take it; secret fields in nested shadow roots refused (${refusals} refusals), ordinary ones usable`;
}
