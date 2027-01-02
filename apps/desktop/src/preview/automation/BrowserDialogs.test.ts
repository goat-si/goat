// discipline-allow: test-no-duplicate-sibling-file split from oversized monolith test file to stay under line budget
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { describe, it, mock, type TestContext } from "node:test";
import { redactText, REDACTION_REPLACEMENT } from "@goat2/secret-redaction";
import { createBrowserJavaScriptDialogs } from "../BrowserJavaScriptDialogs.ts";
import { PREVIEW_SYNC_PROMPT_CHANNEL } from "../GuestProtocol.ts";
import { loaded, rendererTab } from "./testing/browserTab.test.harness.ts";
import { readyCdpStub } from "./testing/automationPorts.test.harness.ts";
import { createTabLife, createTabStore } from "../TabLife.ts";
import { makeListenedWebContents, makeTestPort } from "../../test-fixtures/previewTestkit.ts";
import type { AutomationTabSource } from "./AutomationPorts.ts";
import type { AutomationPort, CdpLease } from "./AutomationPort.ts";
import { serveExtendedTabOp } from "../../screen/ScreenTabOps.ts";
import { maskPendingDialogForThread, observeOpenDialogFastPath } from "./AutomationLeaseHelpers.ts";
import { createDeliverySessions } from "./DeliverySession.ts";
import { DEFAULT_OBSERVATION_LIMITS, finalizeObservation, observationSlots } from "./Observation.ts";
import { MASKED_VALUE } from "./pageSecrets.ts";

const EPOCH = "0".repeat(32);
async function openTab(t: TestContext, thread: string, overrides: Partial<AutomationTabSource>, url = "https://example.test/app", seq = 1) {
  const { ports } = rendererTab(t, EPOCH, "tab-1", 11, "Dialog Page", {
    observeSources: async () => assert.fail("Unexpected observeSources"),
    querySelector: async () => assert.fail("Unexpected querySelector"),
    cdp: async () => ({
      ...readyCdpStub(),
      async send(method) {
        if (method === "Page.handleJavaScriptDialog") throw new Error("No dialog is showing");
        return readyCdpStub().send(method);
      },
    }),
    ...overrides,
  });
  const port = ports.portFor("env-1:" + thread);
  const opened = await port.openAgentTab({ requestId: `${EPOCH}.c:${seq}`, url });
  assert.ok(!("kind" in opened), JSON.stringify(opened));
  return { port, opened };
}

describe("B1a/B1b: AutomationPorts dialog handling & observe fast-path", () => {
  it("B1a: returns refusal('no_open_dialog') without latching unknown_effect when Page.handleJavaScriptDialog throws No dialog is showing", async (t) => {
    const { port, opened } = await openTab(t, "thr-1", { answerJavaScriptDialog: () => false });
    const lease = await port.cdp(opened);
    assert.ok(!("kind" in lease));

    const res = await lease.send("Page.handleJavaScriptDialog", { accept: true }, `${EPOCH}.c:2`);
    assert.ok("kind" in res);
    assert.equal(res.kind, "refused");
    assert.equal(res.reason, "no_open_dialog");

    // A missing dialog must not latch an unknown effect.
    const next = await lease.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 10, y: 10 }, `${EPOCH}.c:3`);
    assert.ok(!("kind" in next));
    assert.equal(next.receipt?.kind, "dispatched");
    lease.end();
  });
  it("B1b: short-circuits observe() when hasOpenDialog is true without calling observeSources or querySelector and masks dialog secrets", async (t) => {
    const testToken = `sk-proj-${crypto.randomUUID().replaceAll("-", "")}`;
    const url = new URL("https://example.test/dialog");
    const queryValue = "secret12345";
    url.searchParams.set("token", queryValue);
    const observeSources = mock.fn(async () => null);
    const querySelector = mock.fn(async () => null);
    const { port, opened } = await openTab(t, "thr-2", {
      observeSources, querySelector,
      hasOpenDialog: () => true,
      observedDialog: () => ({
        type: "prompt",
        message: `Enter token Bearer ${testToken}`,
      }),
    }, url.href, 10);
    const obs = await port.observe(opened, { scope: "#main" });
    assert.ok(!("kind" in obs), `expected observation, got ${JSON.stringify(obs)}`);
    assert.equal(observeSources.mock.callCount(), 0);
    assert.equal(querySelector.mock.callCount(), 0);
    assert.deepEqual(obs.elements, []);
    assert.equal(obs.title, "Dialog Page");
    assert.equal(obs.dialog?.type, "prompt");
    assert.ok(!obs.dialog?.message.includes(testToken));
    assert.ok(obs.dialog?.message.includes("[REDACTED]"));
    assert.ok(!obs.url.includes(queryValue));
  });
  it("B3: refuses document.cookie and cookieStore in evaluate() before calling evaluateExpression", async (t) => {
    const evaluateExpression = mock.fn(async () => ({ value: "leaked" }));
    const { port, opened } = await openTab(t, "thr-b3", { evaluateExpression });
    for (const [idx, expr] of ["document.cookie", "document['coo' + 'kie']", "cookieStore.getAll()"].entries()) {
      const { receipt } = await port.evaluate(`${EPOCH}.c:${idx + 2}`, opened, expr);
      assert.equal(receipt.kind, "refused", expr);
      assert.equal(receipt.reason, "redaction_refused");
      assert.equal(receipt.nothingSent, true);
    }
    assert.equal(evaluateExpression.mock.callCount(), 0);
  });
});

function dialogGuest(id: number, tabId: string, page: string, agent = true) {
  const url = "https://app.example/" + page;
  const ipc = new EventEmitter();
  const guest = Object.assign(new EventEmitter(), { id, ipc, getURL: () => url, isDestroyed: () => false });
  const presented: Array<{ answer: (reply: { accept: boolean }) => boolean }> = [];
  const dialogs = createBrowserJavaScriptDialogs({
    now: () => 1_700_000_000_000,
    ...(!agent && { onPersonDialog: (p) => presented.push(p) }),
  });
  const dispose = dialogs.install(guest as unknown as Electron.WebContents, { tabId, isAgentOrBackground: () => agent });
  function prompt(message: string, defaultPromptText = "") {
    const event = { returnValue: Symbol("unset") as unknown };
    ipc.emit(PREVIEW_SYNC_PROMPT_CHANNEL, event, { message, defaultPromptText });
    return event;
  }
  function run(dialogType: string, messageText: string) {
    const replies: Array<[boolean, string]> = [];
    const frame = dialogType === "alert" ? { origin: "https://app.example" } : undefined;
    guest.emit("-run-dialog", { dialogType, messageText, defaultPromptText: "", frame },
      (ok: boolean, text: string) => replies.push([ok, text]));
    return replies;
  }
  return { guest, url, dialogs, presented, prompt, run, dispose };
}

describe("B7: JS dialogs seq, bounded FIFO queue, and recentAlerts secret redaction", () => {
  it("assigns monotonic seq, queues concurrent dialogs FIFO up to cap, and drains cleanly on cancel", () => {
    const { guest, dialogs, prompt, dispose } = dialogGuest(201, "tab-q", "form");
    const first = prompt("First", "a");
    const second = prompt("Second", "b");
    const third = prompt("Third", "c");
    assert.equal(typeof second.returnValue, "symbol");
    assert.equal(typeof third.returnValue, "symbol");
    for (const [seq, message, event, promptText] of [
      [1, "First", first, "one"],
      [2, "Second", second, "two"],
      [3, "Third", third, null],
    ] as const) {
      assert.equal(dialogs.observedDialog(201)?.message, message);
      assert.equal(dialogs.observedDialog(201)?.seq, seq);
      if (promptText) {
        assert.equal(dialogs.answer(201, { accept: true, promptText }), true);
        assert.equal(event.returnValue, promptText);
      }
    }
    const queued = Array.from({ length: 8 }, (_, i) => prompt("Q" + i));
    for (const event of queued) assert.equal(typeof event.returnValue, "symbol");
    assert.equal(prompt("Overflow").returnValue, null);
    guest.emit("-cancel-dialogs");
    for (const event of [third, ...queued]) assert.equal(event.returnValue, null);
    assert.equal(dialogs.hasOpen(201), false);
    dispose();
  });
  it("buffers auto-accepted recentAlerts (capped at 4) and redacts secrets through finalizeObservation + DeliverySession", () => {
    const { dialogs, run, url, dispose } = dialogGuest(202, "tab-a", "alerts");
    const learned = "super-secret-password-99";
    const sessionValue = "sess_tok_abcdef12345";
    const fields = new URLSearchParams({ secret: learned, cookie: sessionValue });
    const [secretField, cookieField] = fields.toString().split("&");
    for (const message of [
      "Alert 0 dropped", "Alert 1 plain", `Alert 2 ${secretField}`,
      `Alert 3 ${cookieField}`, "Alert 4 done",
    ]) {
      assert.equal(run("alert", message).length, 1);
    }
    assert.equal(dialogs.hasOpen(202), false);
    const recent = dialogs.recentAlerts(202).map((r) => r.message);
    assert.equal(recent.length, 4);
    assert.equal(recent[0], "Alert 1 plain");
    assert.equal(recent[3], "Alert 4 done");
    const sessions = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
    assert.equal(sessions.remember("t1", [learned], [{ name: "sid", value: sessionValue }]), true);
    const masking = sessions.masking("t1");
    assert.ok(!("kind" in masking));
    const obs = finalizeObservation({
      ref: { threadId: "t1", tabId: "tab-a", generation: 1 },
      surfaceGeneration: 1, url, title: "Alerts", elements: [], recentAlerts: recent,
      frames: [{ frameId: "main", parentFrameId: null, url }],
    }, masking, DEFAULT_OBSERVATION_LIMITS);
    assert.ok(obs.recentAlerts);
    assert.equal(obs.recentAlerts.length, 4);
    assert.ok(!obs.recentAlerts.some((s) => s.includes(learned)));
    assert.ok(!obs.recentAlerts.some((s) => s.includes(sessionValue)));
    assert.ok(obs.recentAlerts[1]?.includes(REDACTION_REPLACEMENT));
    assert.ok(obs.recentAlerts[2]?.includes("[redacted]"));

    const slots = observationSlots(obs);
    assert.ok(slots.some((s) => s.get().includes("Alert 1 plain")));
    const verdict = sessions.admit("t1", slots);
    assert.ok(!("kind" in verdict), "redacted recentAlerts should pass delivery admission");
    const maskedPending = maskPendingDialogForThread(sessions, "t1", {
      seq: 7, type: "confirm", message: `Confirm ${learned}?`,
    });
    assert.equal(maskedPending.seq, 7);
    assert.ok(!maskedPending.message.includes(learned));

    dispose();
  });
  it("ignores stale person-dialog presentation answer() callbacks after promotion and preserves fast-path recentAlerts", async () => {
    const { dialogs, presented, run, url, dispose } = dialogGuest(203, "tab-p", "person", false);
    const r1 = run("confirm", "First");
    const r2 = run("confirm", "Second");
    assert.equal(presented.length, 1);

    // Answer #1 via API -> promotes #2.
    assert.equal(dialogs.answer(203, { accept: true }), true);
    assert.deepEqual(r1, [[true, ""]]);
    assert.equal(presented.length, 2);

    // Stale UI callback for #1 MUST return false and NOT settle #2.
    assert.equal(presented[0]!.answer({ accept: false }), false);
    assert.deepEqual(r2, []);
    assert.equal(dialogs.observedDialog(203)?.message, "Second");

    // Current UI callback for #2 succeeds.
    assert.equal(presented[1]!.answer({ accept: true }), true);
    assert.deepEqual(r2, [[true, ""]]);
    // observeOpenDialogFastPath surfaces redacted recentAlerts alongside open dialog seq.
    const sessions = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
    sessions.remember("t-fast", ["top-secret-42"], []);
    const fast = await observeOpenDialogFastPath({
      ref: { threadId: "t-fast", tabId: "tab-p", generation: 1 },
      threadKey: "t-fast", surfaceGeneration: 1, isPopup: false, fallbackUrl: url,
      state: loaded("tab-p", 203, url, "Person"),
      dialog: { seq: 9, type: "confirm", message: "Proceed?" },
      recentAlerts: ["Saw top-secret-42"],
      sessions,
    });
    assert.ok(!("kind" in fast));
    assert.equal(fast.dialog?.seq, 9);
    assert.equal(fast.recentAlerts?.length, 1);
    assert.ok(!fast.recentAlerts?.[0]?.includes("top-secret-42"));
    assert.ok(fast.recentAlerts?.[0]?.includes(MASKED_VALUE));

    dispose();
  });
});

function popupFixture(popupId: number) {
  const kit = makeTestPort();
  const start = "https://example.test/start";
  const guests = new Map<number, ReturnType<typeof makeListenedWebContents>["webContents"]>();
  kit.setFromId((id) => guests.get(id) ?? null);
  const popup = makeListenedWebContents(popupId);
  Object.assign(popup.webContents, { getURL: () => "https://example.test/popup", removeAllListeners: () => undefined });
  const life = createTabLife({
    port: kit.port, store: createTabStore(kit.port),
    control: {
      attachGuestLifecycle: () => () => undefined,
      restoreControlSession: async () => undefined,
      detachControlSession: async () => undefined,
    } as never,
    input: { attach: () => () => undefined } as never,
    screencast: { keepFrameCaptureWebContentsUnthrottled: async () => undefined } as never,
    mainWindow: () => undefined,
    isAgentTab: (id) => id !== "person-tab",
    createManagedPopupHost: () => ({
      webContents: popup.webContents as unknown as Electron.WebContents,
      destroy: () => undefined,
      isDestroyed: () => false,
    }),
  });
  async function register(tabId: string, id: number) {
    type Handler = (details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse;
    let handler: Handler | undefined;
    const { webContents } = makeListenedWebContents(id);
    guests.set(id, Object.assign(webContents, {
      getURL: () => start,
      setWindowOpenHandler: (fn: Handler) => { handler = fn; },
    }));
    await life.createTab(tabId);
    await life.registerWebview(tabId, id);
    assert.ok(handler);
    const open = handler;
    return (url: string, frameName: "_blank" | "auth" = "_blank") => open({
      url, frameName, features: frameName === "auth" ? "width=400,height=500" : "",
      disposition: frameName === "auth" ? "new-window" : "foreground-tab", referrer: { url: start, policy: "default" },
    } as Electron.HandlerDetails);
  }
  return { life, register, popup };
}

describe("B2: TabLife target=_blank routing for agent vs person tabs", () => {
  it("adopts <a target=_blank> (foreground-tab) into ManagedPopupRegistry for agent-owned tabs while blocking IMDS egress and keeping person tabs on emitOpenLink", async () => {
    const { life, register } = popupFixture(901);
    const openLinks: Array<{ tabId: string; url: string }> = [];
    life.subscribeOpenLinks(({ tabId, url }) => openLinks.push({ tabId, url }));
    const agent = await register("agent-tab", 201);
    const person = await register("person-tab", 202);
    const result = agent("https://example.test/new-tab");
    assert.equal(result.action, "allow");
    assert.equal(openLinks.length, 0);
    result.createWindow?.({});
    assert.equal(life.listPopups("agent-tab").length, 1);
    assert.equal(life.listPopups("agent-tab")[0]?.tabId, "agent-tab:popup:1");
    assert.equal(agent("http://169.254.169.254/latest/meta-data/").action, "deny");
    assert.equal(person("https://example.test/person-link").action, "deny");
    assert.deepEqual(openLinks, [{ tabId: "person-tab", url: "https://example.test/person-link" }]);
    await life.closeTab("agent-tab");
    await life.closeTab("person-tab");
  });
});

describe("P0 #3 (BD-209-R1): Managed popup JS dialogs & type_text/set_value/drag dialog guard", () => {
  it("installs jsDialogs on managed popup WebContents and resolves popup tabId in hasOpenDialog/observedDialog/answerJavaScriptDialog", async () => {
    const { life, register, popup } = popupFixture(399);
    const open = await register("opener-tab", 301);
    const result = open("https://example.test/popup", "auth");
    assert.equal(result.action, "allow");
    result.createWindow?.({});
    const popupTabId = "opener-tab:popup:1";
    const runDialog = popup.listeners.get("-run-dialog") as ((dialog: object, reply: (ok: boolean, text: string) => void) => void) | undefined;
    assert.ok(runDialog, "jsDialogs must be installed on managed popup WebContents");

    const waitHandle = life.waitForDialogOpen(popupTabId);
    const answer = mock.fn();
    runDialog({ dialogType: "confirm", messageText: "Proceed in popup?", defaultPromptText: "" }, answer);
    assert.equal((await waitHandle.promise).message, "Proceed in popup?");
    assert.equal(life.hasOpenDialog(popupTabId), true);
    assert.deepEqual(life.observedDialog(popupTabId), {
      seq: 1, type: "confirm", message: "Proceed in popup?", origin: "https://example.test", url: "https://example.test/popup",
    });
    assert.equal(life.answerJavaScriptDialog(popupTabId, { accept: true }), true);
    assert.deepEqual(answer.mock.calls.map((call) => call.arguments), [[true, ""]]);
    assert.equal(life.hasOpenDialog(popupTabId), false);
    await life.closeTab("opener-tab");
  });
  it("attaches pendingDialog in ScreenTabOps for type_text, set_value and drag, which confirms no value", async () => {
    const tabRef = { threadId: "env-1:thr-dlg", tabId: "tab-dlg", generation: 1 };

    for (const [op, request, seq] of [
      ["type_text", { text: "hello" }, 1],
      ["set_value", { target: { kind: "point", point: { x: 50, y: 50 } }, text: "world" }, 2],
      ["drag", { path: [{ x: 10, y: 10 }, { x: 80, y: 80 }], html5: false }, 3],
    ] as const) {
      let dialogOpened = false;
      const lease: CdpLease = {
        leaseId: "lease-" + seq, ref: tabRef,
        send: async (method, _params, requestId) => {
          if (method === "Input.insertText" || method === "Input.dispatchMouseEvent") dialogOpened = true;
          if (!requestId) return { result: {} };
          return { result: {}, receipt: { kind: "dispatched", requestId, ref: tabRef, at: 1 } };
        },
        hold: async () => undefined, end: () => undefined,
      };
      const url = "https://example.test/form";
      const port = {
        cdp: async () => lease,
        observe: async () => ({
          version: 1, ref: tabRef, surfaceGeneration: 1, url, title: "Form",
          frames: [{ frameId: "main", parentFrameId: null, url }],
          elements: [], truncated: false, omitted: { total: 0, byReason: {} },
          limits: { maxElements: 100, maxFrames: 10, maxSelected: 10, maxTextChars: 1000, maxNameChars: 100, maxRunChars: 100, maxUrlChars: 100 },
          delivery: { recipient: tabRef.threadId, seq: 1, historyReset: false },
        }),
        pendingDialog: async () => (dialogOpened ? { type: "confirm" as const, message: `Opened by ${op}` } : null),
      } as unknown as AutomationPort;

      const out = await serveExtendedTabOp({
        port, op, id: `${EPOCH}.c:${seq}`, tabRef, request: request as Record<string, unknown>,
        deadline: 10_000, now: () => 0, maxReplyBytes: 1_000_000,
      });
      assert.equal(out.kind, "ok", op);
      const val = out.value as {
        pendingDialog?: { type: string; message: string };
        _verification?: { verdict: string; evidence: string[] };
      };
      assert.deepEqual(val.pendingDialog, { type: "confirm", message: `Opened by ${op}` }, op);
      assert.deepEqual(val._verification, op === "set_value" ? undefined : { verdict: "confirmed", evidence: ["observed:dialog_opened"] }, op);
    }
  });
});
