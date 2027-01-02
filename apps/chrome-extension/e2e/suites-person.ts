// Real-Chromium E2E Suite 7: what counts as the person's input, and secret fields the page hides in shadow roots, behind
// Korean labels or behind changed DOM functions.
import * as assert from "node:assert/strict";

import { AGENT_INPUT_ECHO_MS } from "../src/takeoverGuards.ts";
import { isRecord, type ExternalTabSummary } from "../src/protocol.ts";
import { waitForCondition, type ChromeExtensionE2EHarness } from "./bridge-harness.ts";
import type { FixtureServers } from "./fixtures.ts";
import {
  CONTROL_BAR,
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
    await waitForCondition("control bar", async () => (await read(harness, tabId, `Boolean(${CONTROL_BAR})`)) || null, 10_000, 50);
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
    await person.send("Runtime.evaluate", { expression: '["mouseup", "keyup"].forEach((kind) => addEventListener(kind, (e) => { document.body.dataset.up = (document.body.dataset.up ?? "") + (e.code ?? kind) + " "; }))' });
    assertOkResult(await harness.cdpCall(tabId, "Input.dispatchKeyEvent", { type: "keyDown", key: "w", code: "KeyW", windowsVirtualKeyCode: 87 }), "a held key");
    assertOkResult(await harness.cdpCall(tabId, "Input.dispatchMouseEvent", { type: "mousePressed", ...button, button: "left", clickCount: 1 }), "a held button");
    // Right after the agent's press: a key is the person's, whatever the grace time.
    await person.send("Input.dispatchKeyEvent", { type: "keyDown", key: "a", code: "KeyA" });
    const yielded = await harness.waitForEvent(yieldOf(tabId), 10_000);
    assert.equal(yielded["reason"], "trusted_click");
    const up = await person.send("Runtime.evaluate", { expression: "document.body.dataset.up" });
    assert.deepEqual(up["result"], { type: "string", value: "mouseup KeyW " }, "what the agent held is let go before the debugger leaves");
  } finally {
    await person.leave();
    await harness.lifecycleReq("close_tab", { externalTabId: tabId }).catch(() => {});
  }

  harness.clearEvents();
  const clicked = await openTab(harness, url);
  await watching(clicked);
  const clicking = await personAt(harness, url);
  try {
    // A page that writes itself anew takes the bar and the listeners with it, and both come back.
    await clicking.send("Runtime.evaluate", { expression: "document.open(); document.write('<button id=\\'action-btn\\'>again</button>'); document.close()" });
    const again = await watching(clicked);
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

/** A press inside a frame, in the page's own process or in another one, and scrolling in a popup window. */
async function runTakeOverElsewhere(harness: ChromeExtensionE2EHarness, fixtures: FixtureServers): Promise<void> {
  const yields = async (tabId: number) => (await harness.waitForEvent((frame) => frame["t"] === "human.yield" && frame["tabId"] === tabId, 10_000))["reason"];
  const inExtension = <T>(script: string) => harness.oracle.evalInExtensionServiceWorker<T>(harness.extensionId, script);
  for (const frame of ["ordinary", "cross-button"]) {
    const url = `${fixtures.originA}/framed-secret?frame=${frame}`;
    harness.clearEvents();
    const tabId = await openTab(harness, url);
    await waitForCondition("the frame", async () => (await read(harness, tabId, 'document.body.dataset.framed === "ready"')) || null, 10_000, 50);
    const { x, y } = await read<{ x: number; y: number }>(harness, tabId, 'document.getElementById("frame").getBoundingClientRect().toJSON()');
    const press = { type: "mousePressed", x: x + 40, y: y + 40, button: "left", clickCount: 1 };
    const person = await personAt(harness, url);
    try {
      if (frame === "ordinary") for (const type of ["mousePressed", "mouseReleased"]) assertOkResult(await harness.cdpCall(tabId, "Input.dispatchMouseEvent", { ...press, type }), "the agent's own press in the frame");
      await person.send("Input.dispatchMouseEvent", press);
      assert.equal(await yields(tabId), "trusted_click", frame);
    } finally {
      await person.leave();
      await harness.lifecycleReq("close_tab", { externalTabId: tabId }).catch(() => {});
    }
  }
  const url = `${fixtures.originA}/yield-test?suite=7-popup`;
  const popup = await inExtension<{ id: number; tabId: number }>(`chrome.windows.create({ url: ${JSON.stringify(url)}, type: "popup", width: 500, height: 500 }).then(({ id, tabs }) => ({ id, tabId: tabs[0].id }))`);
  try {
    await waitForCondition("the popup is claimed", async () => (await harness.lifecycleReq("claim_user_tab", { threadKey: "e2e-suite-7", externalTabId: popup.tabId })).ok || null, 10_000, 100);
    harness.clearEvents();
    const wheel = { type: "mouseWheel", x: 200, y: 200, deltaX: 0, deltaY: 120 };
    assertOkResult(await harness.cdpCall(popup.tabId, "Input.dispatchMouseEvent", wheel), "the agent's own scrolling");
    const person = await personAt(harness, url);
    await person.send("Input.dispatchMouseEvent", wheel);
    assert.equal(await yields(popup.tabId), "trusted_click", "popup");
    await person.leave();
  } finally {
    await inExtension(`chrome.windows.remove(${popup.id}).then(() => true)`);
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

/** What an agent does in an attached tab, through the host's own Chrome engine. */
export async function runSuite8AttachedTab(harness: ChromeExtensionE2EHarness, fixtures: FixtureServers): Promise<string> {
  const thread = "e2e:suite-8";
  const at = (selector: string) => ({ kind: "selector", selector });
  const url = `${fixtures.originA}/attached`;
  const opened = await harness.tab(thread, { op: "open", url });
  const tabRef = opened["tabRef"] as { readonly tabId: string };
  assert.ok(tabRef, JSON.stringify(opened));
  const tabId = Number(tabRef.tabId.split(":").pop());
  const act = (op: string, request: Record<string, unknown> = {}) => harness.tab(thread, { op, tabRef, ...request });
  const ok = async (op: string, request?: Record<string, unknown>) => {
    const outcome = await act(op, request);
    assert.equal(outcome["kind"], "ok", `${op} ${JSON.stringify(request ?? {})}: ${JSON.stringify(outcome).slice(0, 300)}`);
    return outcome;
  };
  const tell = (type: string) =>
    harness.oracle.evalInExtensionPage(`chrome-extension://${harness.extensionId}/popup.html`, `chrome.runtime.sendMessage({ type: "goat.ui.${type}", tabId: ${tabId} })`);
  const titled = (title: string) => waitForCondition(`title ${title}`, async () => (await read<string>(harness, tabId, "document.title")) === title);
  try {
    await waitForTabReady(harness, tabId);

    // A sign-in page is read without its secrets, and only its ordinary fields can be used.
    const seen = JSON.stringify(await ok("observe"));
    for (const shown of ["Continue", "Shared note"]) assert.ok(seen.includes(shown), `observe shows ${shown}`);
    for (const secret of ["S3cr3tPass!", "482913", "730164"]) assert.ok(!seen.includes(secret), `observe hides ${secret}`);
    await ok("type_text", { target: at("#email"), text: "a@example.com" });
    const sum = await ok("evaluate", { expression: "1+1" });
    assert.equal((sum["value"] as { result: number }).result, 2);
    await ok("set_value", { target: at("#comments"), text: "한글" });
    await ok("select", { target: at("#pick"), label: "Two" });
    assert.deepEqual(await read(harness, tabId, "[comments.value, pick.value]"), ["한글", "2"]);
    for (const [op, request] of [
      ["click", { target: at("#secret") }],
      ["click", { target: at("#pin-label") }],
      ["set_value", { target: at("#secret"), text: "x" }],
      ["type_text", { target: at("#code"), text: "1" }],
      ["evaluate", { expression: "document.querySelector('#secret').value = 'x'" }],
    ] as const) {
      assert.notEqual((await act(op, request))["kind"], "ok", `${op} on a secret field`);
      await ok("observe");
    }
    assert.deepEqual(await read(harness, tabId, "[email.value, secret.value, code.value]"), ["a@example.com", "S3cr3tPass!", "482913"]);

    // The moving password field is stilled and covered, and moves again afterwards.
    const shot = (await ok("screenshot"))["value"] as { readonly base64: string; readonly mimeType: string };
    const [red, green] = await harness.oracle.evalInExtensionPage<number[]>(
      `chrome-extension://${harness.extensionId}/popup.html`,
      `fetch("data:${shot.mimeType};base64,${shot.base64}").then((r) => r.blob()).then(createImageBitmap).then((image) => {
        const context = new OffscreenCanvas(image.width, image.height).getContext("2d");
        context.drawImage(image, 0, 0);
        const { data } = context.getImageData(0, 0, image.width, image.height);
        const count = [0, 0];
        for (let i = 0; i < data.length; i += 4) {
          if (data[i] > 200 && data[i + 1] < 60) count[0] += 1;
          if (data[i + 1] > 200 && data[i] < 60) count[1] += 1;
        }
        return count;
      })`,
    );
    assert.ok(red === 0 && Number(green) > 10_000, `the password field is covered (${red} red, ${green} green pixels)`);
    assert.equal(await read(harness, tabId, "document.getAnimations()[0].playbackRate"), 1);

    // The control under the bar takes the agent's click.
    await ok("click", { target: at("#corner") });
    await titled("corner");

    // After a hand-back: no click before the agent looked, and its own click is not the person's.
    await tell("take_over_tab");
    assert.equal((await act("observe"))["reason"], "user_in_control");
    await tell("hand_back_tab");
    await harness.waitForEvent((frame) => frame["t"] === "human.resume" && frame["tabId"] === tabId);
    assert.equal((await act("click", { target: at("#next") }))["reason"], "stale_generation");
    await ok("observe");
    await ok("click", { target: at("#next") });
    await titled("next 1");

    // Back and forward within web pages; an entry of the browser's own stays closed.
    await harness.oracle.evalInExtensionServiceWorker(harness.extensionId, `chrome.tabs.update(${tabId}, { url: "${fixtures.originA}/user-tab" }).then(() => true)`);
    await titled("User Owned Vault Page");
    await ok("history", { direction: "back" });
    assert.equal(await read(harness, tabId, "location.pathname"), "/attached");
    await ok("history", { direction: "forward" });
    assert.equal(await read(harness, tabId, "location.pathname"), "/user-tab");
    const unknown = await harness.cdpCall(tabId, "Page.navigateToHistoryEntry", { entryId: 987_654 });
    assert.deepEqual([unknown.error?.code, unknown.error?.nothingSent], ["restricted_url", true]);

    // The browser's own messages are read from the start of a page the agent opens, without tokens and what a field held.
    // The page's console stays closed. A page back from the cache repeats nothing.
    const second = (await harness.tab(thread, { op: "open", url: `${fixtures.originA}/browser-messages` }))["tabRef"] as { readonly tabId: string };
    const secondId = Number(second.tabId.split(":").pop());
    const becomes = (title: string) => waitForCondition(title, async () => (await read<string>(harness, secondId, "document.title")) === title);
    const told = async () => {
      const logs = (await harness.tab(thread, { op: "logs", tabRef: second }))["value"] as { readonly consoleUnavailable?: boolean; readonly entries: ReadonlyArray<{ readonly kind: string; readonly text: string }> };
      assert.ok(logs.consoleUnavailable && !JSON.stringify(logs).includes("s3cr3t"), JSON.stringify(logs));
      return logs.entries.filter(({ kind }) => kind === "console.error").map(({ text }) => text);
    };
    await becomes("done");
    const said = ["Content Security Policy img-src blocked " + new URL(fixtures.originA).host + ".", "CORS blocked a request to localhost:" + fixtures.portB + ". The answer has no Access-Control-Allow-Origin header."];
    assert.deepEqual(await told(), said);
    await harness.oracle.evalInExtensionServiceWorker(harness.extensionId, `chrome.tabs.update(${secondId}, { url: "${fixtures.originA}/user-tab" }).then(() => true)`);
    await becomes("User Owned Vault Page");
    await harness.tab(thread, { op: "history", tabRef: second, direction: "back" });
    // Chrome may also load the page anew, and then all is said again.
    const how = await waitForCondition("the page is back", async () => { const title = await read<string>(harness, secondId, "document.title"); return title === "restored" || title === "done" ? title : null; });
    assert.deepEqual(await told(), how === "restored" ? said : [...said, ...said]);
    await harness.lifecycleReq("close_tab", { externalTabId: secondId });
  } finally {
    await harness.lifecycleReq("close_tab", { externalTabId: tabId }).catch(() => {});
  }
  return "sign-in page read and used without its secrets, moving password covered in a screenshot, click under the bar, hand-back, back and forward, messages of the browser without tokens";
}

/** Questions the page asks, while other commands of the tab are waiting. */
export async function runSuite9Dialogs(harness: ChromeExtensionE2EHarness, fixtures: FixtureServers): Promise<string> {
  const thread = "e2e:suite-9";
  const foreground = () => harness.oracle.evalInExtensionServiceWorker<number[][]>(harness.extensionId,
    "chrome.windows.getAll({ populate: true }).then(windows => windows.filter(w => w.focused).map(w => [w.id, w.tabs.find(t => t.active).id]))");
  const before = await foreground();
  assert.equal(before.length, 1, "one focused browser window before agent input");
  const opened = await harness.tab(thread, { op: "open", url: `${fixtures.originA}/dialogs` });
  const tabRef = opened["tabRef"] as { readonly tabId: string };
  const tabId = Number(tabRef.tabId.split(":").pop());
  const act = (op: string, request: Record<string, unknown> = {}) => harness.tab(thread, { op, tabRef, ...request });
  const title = () => read<string>(harness, tabId, "document.title");
  const asks = (type: string) => harness.waitForEvent((frame) => frame["method"] === "Page.javascriptDialogOpening" && frame["tabId"] === tabId && isRecord(frame["params"]) && frame["params"]["type"] === type);
  const reply = async (request: Record<string, unknown>) => {
    const outcome = await harness.tab(thread, { op: "dialog", tabRef, ...request }, 4_000);
    assert.equal(outcome["kind"], "ok", `dialog ${JSON.stringify(request)}: ${JSON.stringify(outcome).slice(0, 300)}`);
  };
  const askLater = async () => {
    harness.clearEvents();
    assertOkResult(await harness.cdpCall(tabId, "Runtime.evaluate", { expression: "setTimeout(() => alert('Hold on'), 0)" }), "alert");
    await asks("alert");
  };
  const attached = () => harness.oracle.evalInExtensionServiceWorker<boolean>(harness.extensionId, `chrome.debugger.getTargets().then((all) => all.some((t) => t.tabId === ${tabId} && t.attached))`);
  await waitForTabReady(harness, tabId);

  const at = (selector: string) => ({ kind: "selector", selector });
  const check = async (op: string, request: Record<string, unknown> = {}) => {
    const result = await act(op, request);
    assert.equal(result["kind"], "ok", `${op}: ${JSON.stringify(result).slice(0, 300)}`);
    assert.deepEqual(await foreground(), before, op);
    return result["value"];
  };
  const seen = await check("observe") as { elements: { name: string; backendNodeId: number; frameId: string }[] };
  const entry = seen.elements.find((element) => element.name === "Message");
  assert.ok(entry);
  const target = { kind: "ref", elementRef: { backendNodeId: entry.backendNodeId, frameId: entry.frameId } };
  await check("type_text", { target, text: "한글".normalize("NFD") });
  await check("type_text", { text: " ABC" });
  await check("press_key", { key: "Enter" });
  assert.equal(await title(), "한글 ABC");
  await check("type_text", { target: at("#entry"), text: "안녕하세요", replace: true });
  await check("select", { target: at("#pick"), label: "Blue" });
  assert.equal(await title(), "blue");
  await check("click", { target: at("#agree"), checked: true });
  await check("type_text", { target: at("#editor"), text: "메모\nline" });
  assert.deepEqual(await read(harness, tabId, "[entry.value, pick.value, agree.checked, editor.innerText]"),
    ["안녕하세요", "blue", true, "메모\nline"]);
  await check("click", { target: at("#far") });
  assert.equal(await title(), "far");
  const shot = await check("screenshot") as { base64: string };
  assert.ok(shot.base64.length > 1000);
  const field = at("#my-text-id");
  const value = () => read(harness, tabId, "document.querySelector('#my-text-id').value");
  for (let i = 0; i < 30; i++) {
    const text = `${i} ${"문자".repeat(i % 7)}`;
    await check("set_value", { target: field, text });
    assert.equal(await value(), text);
  }
  for (const kind of ["newtab", "popup"]) {
    await check("click", { target: at("#" + kind) });
    const child = await waitForCondition(kind, () => harness.oracle.evalInExtensionServiceWorker<number | null>(harness.extensionId,
      `chrome.tabs.query({}).then(tabs => tabs.find(t => t.url === "${fixtures.originA}/user-tab?${kind}")?.id ?? null)`));
    await harness.oracle.evalInExtensionServiceWorker(harness.extensionId, `chrome.tabs.remove(${child}).then(() => true)`);
  }

  harness.clearEvents();
  const modal = await harness.tab(thread, { op: "evaluate", tabRef, expression: "document.title = String(confirm('Ready?'))" }, 4000);
  assert.equal(modal["kind"], "ok", JSON.stringify(modal));
  await asks("confirm");
  assert.equal((modal["value"] as {pendingDialog: {type: string}}).pendingDialog.type, "confirm");
  // The public tab dispatcher refreshes a stale address before answering a dialog.
  const deadline = AbortSignal.timeout(2_000);
  const status = await harness.tab(thread, { op: "status", tabRef }, 4000);
  assert.equal(status["kind"], "ok", JSON.stringify(status));
  await reply({ accept: true });
  deadline.throwIfAborted();
  assert.equal(await title(), "true");

  // One question right after the other, each answered while the click that asked is still open.
  harness.clearEvents();
  await act("observe");
  const click = act("click", { target: { kind: "selector", selector: "#ask" } });
  await asks("confirm");
  await reply({ accept: true });
  await asks("prompt");
  await reply({ accept: true, promptText: "yes" });
  await click;
  assert.equal(await title(), "true yes");
  assert.deepEqual(await foreground(), before);

  // A press that ran out of time while it waited is never sent afterwards.
  const { x, y } = await read<{ x: number; y: number }>(harness, tabId, "(({ x, y, width, height }) => ({ x: x + width / 2, y: y + height / 2 }))(document.querySelector('#count').getBoundingClientRect())");
  await askLater();
  const waiting = [
    harness.cdpCall(tabId, "Runtime.evaluate", { expression: "1" }, undefined, 2_500),
    ...["mousePressed", "mouseReleased"].map((type) => harness.cdpCall(tabId, "Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 }, undefined, 2_500)),
  ];
  assert.deepEqual((await Promise.all(waiting)).map((res) => res.ok), [false, false, false]);
  await reply({ accept: true });
  assert.equal(await title(), "true yes");

  // The end of a turn leaves an open question alone, and lets go of the tab once it is answered.
  await askLater();
  await harness.turnEnded(thread);
  assert.equal(await attached(), true);
  await reply({ accept: true });
  await harness.turnEnded(thread);
  assert.equal(await attached(), false);
  assert.equal((await act("observe"))["kind"], "ok", "the tab is taken up again");

  // Closing waits for no answer: neither to an open question nor to "leave this page?".
  const closes = async (id: number, why: string) => assertOkValue(await harness.lifecycleReq("close_tab", { externalTabId: id }, 4_000), `close_tab ${why}`);
  await askLater();
  await closes(tabId, "with an open question");
  // A page the agent alone used is unloaded. One a person used in between keeps asking them.
  for (const used of [false, true]) {
    const url = `${fixtures.originA}/dialogs?used=${used}`;
    const page = await harness.tab(thread, { op: "open", url });
    const id = Number((page["tabRef"] as { readonly tabId: string }).tabId.split(":").pop());
    await waitForTabReady(harness, id);
    assertOkResult(await harness.cdpCall(id, "Runtime.evaluate", { expression: "addEventListener('beforeunload', (event) => event.preventDefault())" }), "beforeunload");
    if (used) {
      await harness.turnEnded(thread);
      const person = await personAt(harness, url);
      for (const type of ["mousePressed", "mouseReleased"]) await person.send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
      await person.leave();
      assert.equal((await harness.tab(thread, { op: "observe", tabRef: page["tabRef"] }))["kind"], "ok");
      assert.equal((await harness.lifecycleReq("close_tab", { externalTabId: id }, 2_500)).ok, false, "the person is asked first");
    } else {
      await dispatchMouseClick(harness, id, x, y);
      await closes(id, "a page that asks to stay");
    }
    const left = await harness.oracle.evalInExtensionServiceWorker<boolean>(harness.extensionId, `chrome.tabs.get(${id}).then(() => true, () => false)`);
    assert.equal(left, used, `the tab is ${used ? "kept" : "gone"}`);
    if (used) await harness.oracle.evalInExtensionServiceWorker(harness.extensionId, `chrome.tabs.discard(${id}).then(() => chrome.tabs.remove(${id})).then(() => true)`);
  }
  return "background text, controls, popup, screenshot, chained questions answered, no late press, turn end and closing with an open question, a person's page asks before it closes";
}

export async function runSuite7PersonInputAndHiddenSecrets(harness: ChromeExtensionE2EHarness, fixtures: FixtureServers): Promise<string> {
  await runPersonInput(harness, fixtures);
  await runTakeOver(harness, fixtures);
  await runTakeOverElsewhere(harness, fixtures);
  const refusals = await runHiddenSecretFields(harness, fixtures);
  return `agent clicks and a person's scrolling keep control, a person's key, press (also in a frame), Take over click and scrolling in a popup take it; secret fields in nested shadow roots refused (${refusals} refusals), ordinary ones usable`;
}
