// B7 regression tests: co-driving wheel/popup/sentAt races, JS dialog seq + FIFO queue + recentAlerts redaction.
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import { redactText, REDACTION_REPLACEMENT } from "@goat2/secret-redaction";
import { createBrowserJavaScriptDialogs } from "../BrowserJavaScriptDialogs.ts";
import * as GuestProtocol from "../GuestProtocol.ts";
import { agentInputOptionsForCdp, createGuestInput, HUMAN_INPUT_IDLE_MS } from "../Input.ts";
import { createTabStore } from "../TabLife.ts";
import { composePopupAttachCleanup } from "../TabLifePopupHelpers.ts";
import {
  makeListenedWebContents,
  makeTestHostWebContents,
  makeTestPort,
} from "../../test-fixtures/previewTestkit.ts";
import { syntheticPopupTabState } from "./AutomationPopupBridge.ts";
import { createDeliverySessions } from "./DeliverySession.ts";
import {
  DEFAULT_OBSERVATION_LIMITS,
  finalizeObservation,
  observationSlots,
  type ObservationDraft,
} from "./Observation.ts";
import { MASKED_VALUE } from "./pageSecrets.ts";

interface FakeSyncEvent {
  senderFrame?: { origin?: string } | null;
  returnValue: unknown;
}

function makeDialogGuest(id: number, url = "https://app.example/page") {
  const listeners = new Map<string, Array<(...args: unknown[]) => void>>();
  const ipcListeners = new Map<string, Array<(event: FakeSyncEvent, payload: unknown) => void>>();
  let destroyed = false;
  const ipc = {
    on(channel: string, listener: (event: FakeSyncEvent, payload: unknown) => void) {
      const list = ipcListeners.get(channel) ?? [];
      list.push(listener);
      ipcListeners.set(channel, list);
    },
    off(channel: string, listener: (event: FakeSyncEvent, payload: unknown) => void) {
      const list = ipcListeners.get(channel);
      if (!list) return;
      const idx = list.indexOf(listener);
      if (idx >= 0) list.splice(idx, 1);
    },
    emitSync(channel: string, event: FakeSyncEvent, payload: unknown) {
      for (const fn of [...(ipcListeners.get(channel) ?? [])]) fn(event, payload);
    },
  };
  const guest = {
    id,
    ipc,
    isDestroyed: () => destroyed,
    getURL: () => url,
    on(event: string, listener: (...args: unknown[]) => void) {
      const list = listeners.get(event) ?? [];
      list.push(listener);
      listeners.set(event, list);
    },
    once(event: string, listener: (...args: unknown[]) => void) {
      const wrapper = (...args: unknown[]) => {
        guest.off(event, wrapper);
        listener(...args);
      };
      guest.on(event, wrapper);
    },
    off(event: string, listener: (...args: unknown[]) => void) {
      const list = listeners.get(event);
      if (!list) return;
      const idx = list.indexOf(listener);
      if (idx >= 0) list.splice(idx, 1);
    },
    removeAllListeners(event: string) {
      listeners.delete(event);
    },
  };
  return {
    guest: guest as unknown as Electron.WebContents,
    ipc,
    emit(event: string, ...args: unknown[]) {
      for (const fn of [...(listeners.get(event) ?? [])]) fn(...args);
    },
    destroy() {
      destroyed = true;
      for (const fn of [...(listeners.get("destroyed") ?? [])]) fn();
    },
  };
}

describe("B7: co-driving residual races (wheel, popup input, cleanup)", () => {
  it("classifies mouseWheel CDP dispatch as wheel echo and absorbs only matching wheel echoes", async () => {
    assert.deepEqual(
      agentInputOptionsForCdp("Input.dispatchMouseEvent", { type: "mouseWheel", x: 120, y: 240, deltaY: 180 }),
      { kind: "wheel", echo: { kind: "wheel", x: 120, y: 240 } },
    );

    const kit = makeTestPort("darwin");
    const store = createTabStore(kit.port);
    store.set("tab_wheel", {
      tabId: "tab_wheel",
      webContentsId: 77,
      navStatus: { kind: "Success", url: "https://example.com/", title: "Wheel" },
      canGoBack: false,
      canGoForward: false,
      zoomFactor: 1,
      pictureInPicture: false,
      colorScheme: "system",
      audioMuted: false,
      audible: false,
      controller: "agent",
      capturing: false,
      updatedAt: store.nowIso(),
    });
    const input = createGuestInput({ port: kit.port, store });
    const host = makeTestHostWebContents();
    const guest = makeListenedWebContents(77);
    Object.assign(guest.webContents, { hostWebContents: host });
    kit.setFromId(() => guest.webContents);
    const detach = input.attach("tab_wheel", guest.webContents as unknown as Electron.WebContents);

    const onHumanInput = guest.ipcListeners.get(GuestProtocol.HUMAN_INPUT_CHANNEL) as
      | ((event: unknown, raw?: unknown) => void)
      | undefined;
    assert.ok(onHumanInput, "human-input listener must be attached");

    // Agent wheel dispatch suppresses its own wheel echo and never hands tab to human.
    await input.withAgentInputInjection(
      "tab_wheel",
      async () => {
        onHumanInput({}, { kind: "wheel", x: 120, y: 240, sentAt: kit.port.now() });
      },
      { kind: "wheel", echo: { kind: "wheel", x: 120, y: 240 } },
    );
    assert.equal(store.get().get("tab_wheel")?.controller, "agent");

    // During wheel release grace window, a concurrent real human pointer click MUST still win control.
    onHumanInput({}, { kind: "pointer", x: 300, y: 300, button: 0, sentAt: kit.port.now() + 5 });
    assert.equal(store.get().get("tab_wheel")?.controller, "human");
    assert.equal(input.isHumanControlling("tab_wheel"), true);

    // After idle timeout, incidental human control clears.
    kit.clock.advance(HUMAN_INPUT_IDLE_MS + 50);
    assert.equal(store.get().get("tab_wheel")?.controller, "none");
    assert.equal(input.isHumanControlling("tab_wheel"), false);

    // Real human wheel after idle flips controller to human.
    onHumanInput({}, { kind: "wheel", x: 500, y: 500, sentAt: kit.port.now() });
    assert.equal(store.get().get("tab_wheel")?.controller, "human");

    detach();
  });

  it("tracks human control on managed popups and detaches input in composePopupAttachCleanup", () => {
    const kit = makeTestPort("darwin");
    const store = createTabStore(kit.port);
    const input = createGuestInput({ port: kit.port, store });
    const popupWc = makeListenedWebContents(88);
    kit.setFromId(() => popupWc.webContents);

    const popupTabId = "tab_main:popup:1";
    const detachInput = input.attach(popupTabId, popupWc.webContents as unknown as Electron.WebContents);
    const onHumanInput = popupWc.ipcListeners.get(GuestProtocol.HUMAN_INPUT_CHANNEL) as
      | ((event: unknown, raw?: unknown) => void)
      | undefined;
    assert.ok(onHumanInput);

    assert.equal(input.isHumanControlling(popupTabId), false);
    const popupRecord = {
      tabId: popupTabId,
      openerTabId: "tab_main",
      webContents: popupWc.webContents as unknown as Electron.WebContents,
      url: "https://popup.example/login",
      title: "Popup",
      adopted: true,
      hidden: false,
      createdAt: "2026-12-12T00:00:00.000Z",
    } as unknown as Parameters<typeof syntheticPopupTabState>[0];
    assert.equal(syntheticPopupTabState(popupRecord, input.isHumanControlling(popupTabId) ? "human" : "agent")?.controller, "agent");

    // Human clicks inside the popup -> isHumanControlling flips true -> syntheticPopupTabState reports "human".
    onHumanInput({}, { kind: "pointer", x: 10, y: 20, button: 0, sentAt: kit.port.now() });
    assert.equal(input.isHumanControlling(popupTabId), true);
    assert.equal(syntheticPopupTabState(popupRecord, input.isHumanControlling(popupTabId) ? "human" : "agent")?.controller, "human");

    // composePopupAttachCleanup runs disposeDialogs, detachInput, and detachControlSession even if one throws.
    const order: string[] = [];
    const detachControlSession = mock.fn(async () => {
      order.push("detachControl");
    });
    const cleanup = composePopupAttachCleanup(
      () => {
        order.push("disposeDialogs");
      },
      { detachControlSession },
      88,
      () => {
        order.push("detachInput");
        detachInput();
      },
    );
    cleanup();
    assert.deepEqual(order, ["disposeDialogs", "detachInput", "detachControl"]);
    assert.equal(input.isHumanControlling(popupTabId), false);
  });
});

describe("B7: JS dialogs seq, bounded FIFO queue, and recentAlerts secret redaction", () => {
  it("assigns monotonic seq, queues concurrent dialogs FIFO up to cap, and drains cleanly on cancel", () => {
    const channel = (GuestProtocol as Record<string, string>)["PREVIEW_SYNC_PROMPT_CHANNEL"]!;
    const { guest, ipc, emit } = makeDialogGuest(201, "https://app.example/form");
    const dialogs = createBrowserJavaScriptDialogs({ now: () => 1_700_000_000_000 });
    const dispose = dialogs.install(guest, { tabId: "tab-q", isAgentOrBackground: () => true });

    // Open 1 active dialog + 2 queued concurrent dialogs.
    const ev1: FakeSyncEvent = { returnValue: Symbol("unset") };
    const ev2: FakeSyncEvent = { returnValue: Symbol("unset") };
    const ev3: FakeSyncEvent = { returnValue: Symbol("unset") };
    ipc.emitSync(channel, ev1, { message: "First", defaultPromptText: "a" });
    ipc.emitSync(channel, ev2, { message: "Second", defaultPromptText: "b" });
    ipc.emitSync(channel, ev3, { message: "Third", defaultPromptText: "c" });

    assert.equal(dialogs.observedDialog(201)?.message, "First");
    assert.equal(dialogs.observedDialog(201)?.seq, 1);
    assert.equal(typeof ev2.returnValue, "symbol", "second dialog should stay queued, not immediately dismissed");
    assert.equal(typeof ev3.returnValue, "symbol", "third dialog should stay queued");

    // Answering First promotes Second with monotonic seq=2.
    assert.equal(dialogs.answer(201, { accept: true, promptText: "one" }), true);
    assert.equal(ev1.returnValue, "one");
    assert.equal(dialogs.observedDialog(201)?.message, "Second");
    assert.equal(dialogs.observedDialog(201)?.seq, 2);

    // Answering Second promotes Third with monotonic seq=3.
    assert.equal(dialogs.answer(201, { accept: true, promptText: "two" }), true);
    assert.equal(ev2.returnValue, "two");
    assert.equal(dialogs.observedDialog(201)?.message, "Third");
    assert.equal(dialogs.observedDialog(201)?.seq, 3);

    // Queue 8 more dialogs (cap = 8) + 1 overflow (9th queued) -> overflow is immediately dismissed.
    const queuedEvents: FakeSyncEvent[] = [];
    for (let i = 0; i < 8; i += 1) {
      const ev: FakeSyncEvent = { returnValue: Symbol("unset") };
      queuedEvents.push(ev);
      ipc.emitSync(channel, ev, { message: `Q${i}`, defaultPromptText: "" });
      assert.equal(typeof ev.returnValue, "symbol");
    }
    const overflowEv: FakeSyncEvent = { returnValue: Symbol("unset") };
    ipc.emitSync(channel, overflowEv, { message: "Overflow", defaultPromptText: "" });
    assert.equal(overflowEv.returnValue, null, "overflow beyond queue cap must fail-closed immediately");

    // -cancel-dialogs drains active + all 8 queued dialogs cleanly with null.
    emit("-cancel-dialogs");
    assert.equal(ev3.returnValue, null);
    for (const ev of queuedEvents) {
      assert.equal(ev.returnValue, null);
    }
    assert.equal(dialogs.hasOpen(201), false);
    dispose();
  });

  it("buffers auto-accepted recentAlerts (capped at 4) and redacts secrets through finalizeObservation + DeliverySession", () => {
    const { guest, emit } = makeDialogGuest(202, "https://app.example/alerts");
    const dialogs = createBrowserJavaScriptDialogs({ now: () => 1_700_000_000_000 });
    const dispose = dialogs.install(guest, { tabId: "tab-a", isAgentOrBackground: () => true });

    // Fire 5 auto-accepted alerts (agent/background tab); only last 4 kept.
    const alertMessages = [
      "Alert 0 dropped",
      "Alert 1 plain",
      "Alert 2 secret=super-secret-password-99",
      "Alert 3 cookie=sess_tok_abcdef12345",
      "Alert 4 done",
    ];
    for (const msg of alertMessages) {
      let called = false;
      emit(
        "-run-dialog",
        { dialogType: "alert", messageText: msg, defaultPromptText: "", frame: { origin: "https://app.example" } },
        () => {
          called = true;
        },
      );
      assert.equal(called, true);
    }
    assert.equal(dialogs.hasOpen(202), false);
    const recent = dialogs.recentAlerts(202).map((r) => r.message);
    assert.equal(recent.length, 4);
    assert.equal(recent[0], "Alert 1 plain");
    assert.equal(recent[3], "Alert 4 done");

    // Pass recentAlerts through finalizeObservation + DeliverySession with learned secrets.
    const sessions = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
    assert.equal(
      sessions.remember("t1", ["super-secret-password-99"], [{ name: "sid", value: "sess_tok_abcdef12345" }]),
      true,
    );
    const masking = sessions.masking("t1");
    assert.ok(!("kind" in masking));
    const draft: ObservationDraft = {
      ref: { threadId: "t1", tabId: "tab-a", generation: 1 },
      surfaceGeneration: 1,
      url: "https://app.example/alerts",
      title: "Alerts",
      frames: [{ frameId: "main", parentFrameId: null, url: "https://app.example/alerts" }],
      elements: [],
      recentAlerts: recent,
    };
    const obs = finalizeObservation(draft, masking, DEFAULT_OBSERVATION_LIMITS);
    assert.ok(obs.recentAlerts);
    assert.equal(obs.recentAlerts.length, 4);
    assert.ok(!obs.recentAlerts.some((s) => s.includes("super-secret-password-99")));
    assert.ok(!obs.recentAlerts.some((s) => s.includes("sess_tok_abcdef12345")));
    assert.ok(obs.recentAlerts[1]?.includes(MASKED_VALUE));
    assert.ok(obs.recentAlerts[2]?.includes("[redacted]"));

    const slots = observationSlots(obs);
    assert.ok(slots.some((s) => s.get().includes("Alert 1 plain")));
    const verdict = sessions.admit("t1", slots);
    assert.ok(!("kind" in verdict), "redacted recentAlerts should pass delivery admission");

    dispose();
  });
});
