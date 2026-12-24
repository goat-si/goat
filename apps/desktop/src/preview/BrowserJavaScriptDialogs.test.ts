import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { clearTabEmulation } from "./automation/AutomationEmulation.ts";
import { createBrowserJavaScriptDialogs } from "./BrowserJavaScriptDialogs.ts";
import * as GuestProtocol from "./GuestProtocol.ts";
import { noticePopupLimit } from "./TabLifePopupHelpers.ts";

interface FakeGuestIpc {
  readonly listeners: Map<string, Array<(event: FakeSyncEvent, payload: unknown) => void>>;
  on(channel: string, listener: (event: FakeSyncEvent, payload: unknown) => void): void;
  off(channel: string, listener: (event: FakeSyncEvent, payload: unknown) => void): void;
  emitSync(channel: string, event: FakeSyncEvent, payload: unknown): void;
}

interface FakeSyncEvent {
  senderFrame?: { origin?: string } | null;
  returnValue: unknown;
}

function makeFakeGuest(id: number, url = "https://app.example/page") {
  const listeners = new Map<string, Array<(...args: unknown[]) => void>>();
  const ipcListeners = new Map<string, Array<(event: FakeSyncEvent, payload: unknown) => void>>();
  let destroyed = false;
  const ipc: FakeGuestIpc = {
    listeners: ipcListeners,
    on(channel, listener) {
      const list = ipcListeners.get(channel) ?? [];
      list.push(listener);
      ipcListeners.set(channel, list);
    },
    off(channel, listener) {
      const list = ipcListeners.get(channel);
      if (!list) return;
      const idx = list.indexOf(listener);
      if (idx >= 0) list.splice(idx, 1);
      if (list.length === 0) ipcListeners.delete(channel);
    },
    emitSync(channel, event, payload) {
      for (const fn of [...(ipcListeners.get(channel) ?? [])]) {
        fn(event, payload);
      }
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

describe("B1a: BrowserJavaScriptDialogs sync prompt IPC", () => {
  it("answers sync prompt via per-guest ipc, caps message/default lengths, and derives origin from senderFrame", () => {
    const channel = (GuestProtocol as Record<string, string>)["PREVIEW_SYNC_PROMPT_CHANNEL"];
    assert.equal(channel, "preview:sync-prompt");

    const { guest, ipc } = makeFakeGuest(101, "https://top.example/app");
    const dialogs = createBrowserJavaScriptDialogs({ now: () => 1_700_000_000_000 });
    const dispose = dialogs.install(guest, { tabId: "tab-1", isAgentOrBackground: () => true });

    const longMsg = "M".repeat(70_000);
    const longDefault = "D".repeat(70_000);
    const event: FakeSyncEvent = {
      senderFrame: { origin: "https://frame.example" },
      returnValue: Symbol("unset"),
    };
    ipc.emitSync(channel, event, {
      message: longMsg,
      defaultPromptText: longDefault,
      origin: "https://spoofed.evil",
    });

    assert.equal(dialogs.hasOpen(101), true);
    const open = dialogs.getState(101).open;
    assert.ok(open);
    assert.equal(open.type, "prompt");
    assert.equal(open.origin, "https://frame.example");
    assert.equal(open.message.length, 65_536);
    assert.equal(open.defaultPromptText.length, 65_536);

    assert.equal(dialogs.answer(101, { accept: true, promptText: "typed-answer" }), true);
    assert.equal(event.returnValue, "typed-answer");
    assert.equal(dialogs.hasOpen(101), false);

    // Cancel settles returnValue to null and falls back to guest.getURL() origin when senderFrame is missing.
    const cancelEvent: FakeSyncEvent = { returnValue: Symbol("unset") };
    ipc.emitSync(channel, cancelEvent, { message: "Confirm?", defaultPromptText: "abc" });
    assert.equal(dialogs.getState(101).open?.origin, "https://top.example");
    assert.equal(dialogs.answer(101, { accept: false }), true);
    assert.equal(cancelEvent.returnValue, null);

    dispose();
    assert.equal(ipc.listeners.get(channel)?.length ?? 0, 0);
  });

  it("fail-closed settles sync prompt returnValue=null on -cancel-dialogs, cross-document navigation, and dispose", () => {
    const channel = (GuestProtocol as Record<string, string>)["PREVIEW_SYNC_PROMPT_CHANNEL"];
    assert.equal(channel, "preview:sync-prompt");

    const { guest, ipc, emit } = makeFakeGuest(102, "https://site.example/start");
    const cancelledIds: number[] = [];
    const dialogs = createBrowserJavaScriptDialogs({
      onDialogsCancelled: (id) => cancelledIds.push(id),
    });
    const dispose = dialogs.install(guest, { tabId: "tab-2", isAgentOrBackground: () => true });

    // 1. -cancel-dialogs settles returnValue to null.
    const ev1: FakeSyncEvent = { returnValue: Symbol("unset") };
    ipc.emitSync(channel, ev1, { message: "Step 1", defaultPromptText: "" });
    emit("-cancel-dialogs");
    assert.equal(ev1.returnValue, null);
    assert.equal(dialogs.hasOpen(102), false);
    assert.deepEqual(cancelledIds, [102]);

    // 2. Same-document navigation does NOT dismiss open dialog; cross-document navigation DOES.
    const ev2: FakeSyncEvent = { returnValue: Symbol("unset") };
    ipc.emitSync(channel, ev2, { message: "Step 2", defaultPromptText: "" });
    emit("did-start-navigation", { isMainFrame: true, isSameDocument: true });
    assert.equal(dialogs.hasOpen(102), true);
    emit("did-start-navigation", { isMainFrame: true, isSameDocument: false });
    assert.equal(ev2.returnValue, null);
    assert.equal(dialogs.hasOpen(102), false);

    // 3. dispose() settles returnValue to null and unregisters guest.ipc listener.
    const ev3: FakeSyncEvent = { returnValue: Symbol("unset") };
    ipc.emitSync(channel, ev3, { message: "Step 3", defaultPromptText: "" });
    dispose({ closing: true });
    assert.equal(ev3.returnValue, null);
    assert.equal(dialogs.hasOpen(102), false);
    assert.equal(ipc.listeners.get(channel)?.length ?? 0, 0);
  });
});

describe("#5783: a person-owned tab's beforeunload asks Leave or Cancel", () => {
  it("asks synchronously each time, leaves only on Leave, and stays on Cancel or a prompt that fails", () => {
    const { guest, emit } = makeFakeGuest(201, "http://127.0.0.1:48991/beforeunload?human=1");
    const asked: unknown[] = [];
    let answer: boolean | Error = false;
    const dialogs = createBrowserJavaScriptDialogs();
    dialogs.install(guest, {
      tabId: "tab-person",
      isAgentOrBackground: () => false,
      onBeforeUnload: (request) => {
        asked.push(request);
        if (answer instanceof Error) throw answer;
        return answer;
      },
    });
    const unload = (): number => {
      let left = 0;
      emit("will-prevent-unload", { preventDefault: () => { left += 1; } });
      return left;
    };
    assert.equal(unload(), 0, "Cancel keeps the dirty page");
    answer = true;
    assert.equal(unload(), 1, "Leave lets the navigation go");
    assert.equal(unload(), 1, "a second Leave on the same page asks again");
    answer = new Error("prompt failed");
    assert.equal(unload(), 0, "a prompt that fails keeps the page");
    assert.deepEqual(asked, Array(4).fill({ webContentsId: 201, tabId: "tab-person", origin: "http://127.0.0.1:48991" }));
  });

  it("agent and background tabs leave without asking until a person takes over; the dialogs' own prompt serves every install", () => {
    const asked: number[] = [];
    let leave = true;
    const dialogs = createBrowserJavaScriptDialogs({
      onBeforeUnload: ({ webContentsId }) => {
        asked.push(webContentsId);
        return leave;
      },
    });
    let agentOwned = true;
    const tab = makeFakeGuest(202);
    dialogs.install(tab.guest, { tabId: "tab-agent", isAgentOrBackground: () => agentOwned });
    const unload = (): number => {
      let left = 0;
      tab.emit("will-prevent-unload", { preventDefault: () => { left += 1; } });
      return left;
    };
    assert.equal(unload(), 1, "an agent tab never blocks on beforeunload");
    assert.deepEqual(asked, []);
    agentOwned = false;
    leave = false;
    assert.equal(unload(), 0, "after a takeover the person is asked, and Cancel stays");
    assert.deepEqual(asked, [202]);
    // Installing again (a popup or an early guest updates its options) keeps the prompt.
    dialogs.install(tab.guest, { tabId: "tab-agent" });
    leave = true;
    assert.equal(unload(), 1);
    assert.deepEqual(asked, [202, 202]);

    // A person's tab that is only in the background (focus elsewhere) still asks; only the agent driving it leaves.
    const backgroundPerson = makeFakeGuest(204);
    dialogs.install(backgroundPerson.guest, { tabId: "tab-person", isAgentOrBackground: () => true, isAgentDriven: () => false });
    leave = false;
    let backgroundLeft = 0;
    backgroundPerson.emit("will-prevent-unload", { preventDefault: () => { backgroundLeft += 1; } });
    assert.equal(backgroundLeft, 0);
    assert.deepEqual(asked, [202, 202, 204]);

    const bare = createBrowserJavaScriptDialogs();
    const unprompted = makeFakeGuest(203);
    bare.install(unprompted.guest, { isAgentOrBackground: () => false });
    let left = 0;
    unprompted.emit("will-prevent-unload", { preventDefault: () => { left += 1; } });
    assert.equal(left, 0, "without a prompt to ask, the page keeps its unsaved work");
  });
});

describe("G2-BRW-3: JS dialog frame origin/URL sanitization and additive preservation", () => {
  it("strips query, fragment, and credentials from frame URL, normalizes origin, and exposes them additively in observedDialog()", () => {
    const { guest, emit } = makeFakeGuest(301, "https://top.example/dashboard?top_secret=999#frag");
    const dialogs = createBrowserJavaScriptDialogs({ now: () => 1_700_000_000_000 });
    const dispose = dialogs.install(guest, { tabId: "tab-origin", isAgentOrBackground: () => true });

    const answers: Array<[boolean, string]> = [];
    emit(
      "-run-dialog",
      {
        dialogType: "confirm",
        messageText: "Submit order?",
        defaultPromptText: "",
        frame: {
          origin: "https://Sub.Frame.EXAMPLE:443",
          url: "https://user:pass@Sub.Frame.EXAMPLE:443/checkout/pay?token=secret-token-123#section",
        },
      },
      (ok: boolean, text: string) => answers.push([ok, text]),
    );

    const observed = dialogs.observedDialog(301);
    assert.deepEqual(observed, {
      seq: 1,
      type: "confirm",
      message: "Submit order?",
      origin: "https://sub.frame.example",
      url: "https://sub.frame.example/checkout/pay",
    });
    const record = dialogs.getState(301).open;
    assert.equal(record?.origin, "https://sub.frame.example");
    assert.equal(record?.url, "https://sub.frame.example/checkout/pay");

    assert.equal(dialogs.answer(301, { accept: true }), true);
    assert.deepEqual(answers, [[true, ""]]);
    dispose();
  });

  it("omits origin and url cleanly when frame URL/origin is unparseable or non-HTTP(S) without exposing raw strings", () => {
    const { guest, emit } = makeFakeGuest(302, "about:blank");
    const dialogs = createBrowserJavaScriptDialogs({ now: () => 1_700_000_000_000 });
    const dispose = dialogs.install(guest, { tabId: "tab-unparseable", isAgentOrBackground: () => true });

    for (const badFrame of [
      { url: "not a url ?token=leak", origin: "raw-unparsed-origin" },
      { url: "data:text/html,<script>alert('secret')</script>", origin: "null" },
      { url: "javascript:alert('secret')", origin: "" },
      { url: "file:///Users/alice/secret.html", origin: "file://" },
      { url: "about:blank", origin: "null" },
    ]) {
      emit(
        "-run-dialog",
        { dialogType: "confirm", messageText: "Check", defaultPromptText: "", frame: badFrame },
        () => undefined,
      );
      const observed = dialogs.observedDialog(302);
      assert.ok(observed);
      assert.equal("origin" in observed, false, `must omit origin for ${JSON.stringify(badFrame)}`);
      assert.equal("url" in observed, false, `must omit url for ${JSON.stringify(badFrame)}`);
      assert.equal(dialogs.getState(302).open?.origin, "");
      assert.equal(dialogs.getState(302).open?.url, undefined);
      assert.equal(dialogs.answer(302, { accept: false }), true);
    }

    dispose();
  });

  it("captures sanitized senderFrame.url on sync prompt IPC and never borrows top-frame url for an origin-only subframe", () => {
    const channel = (GuestProtocol as Record<string, string>)["PREVIEW_SYNC_PROMPT_CHANNEL"] ?? "preview:sync-prompt";
    const { guest, ipc } = makeFakeGuest(303, "https://top.example/parent?secret=abc#top");
    const dialogs = createBrowserJavaScriptDialogs({ now: () => 1_700_000_000_000 });
    const dispose = dialogs.install(guest, { tabId: "tab-sync", isAgentOrBackground: () => true });

    const ev1 = {
      senderFrame: {
        origin: "https://widget.example",
        url: "https://widget.example/embed/form?api_key=supersecret#h",
      },
      returnValue: Symbol("unset") as unknown,
    };
    ipc.emitSync(channel, ev1, { message: "Code?", defaultPromptText: "" });
    assert.deepEqual(dialogs.observedDialog(303), {
      seq: 1,
      type: "prompt",
      message: "Code?",
      origin: "https://widget.example",
      url: "https://widget.example/embed/form",
    });
    assert.equal(dialogs.answer(303, { accept: false }), true);

    // Origin-only subframe must preserve origin without guessing url from top-frame guest.getURL().
    const ev2 = {
      senderFrame: { origin: "https://other.example" },
      returnValue: Symbol("unset") as unknown,
    };
    ipc.emitSync(channel, ev2, { message: "Other?", defaultPromptText: "" });
    assert.deepEqual(dialogs.observedDialog(303), {
      seq: 2,
      type: "prompt",
      message: "Other?",
      origin: "https://other.example",
    });
    assert.equal(dialogs.answer(303, { accept: false }), true);
    dispose();
  });

  it("keeps an audit entry when an agent's page is left with unsaved work, and none when a person answered", () => {
    const events: Array<{ id: number; type: string; origin: string }> = [];
    const dialogs = createBrowserJavaScriptDialogs({ now: () => 42, onDialogEvent: (id, record) => events.push({ id, type: record.type, origin: record.origin }), onBeforeUnload: () => true });
    let agentDrives = true;
    const tab = makeFakeGuest(205, "https://app.example/doc?token=1");
    dialogs.install(tab.guest, { isAgentDriven: () => agentDrives });
    tab.emit("will-prevent-unload", { preventDefault: () => undefined });
    const expected = { seq: 1, type: "beforeunload", message: "", defaultPromptText: "", origin: "https://app.example", autoAccepted: true, timestamp: 42 };
    assert.deepEqual(dialogs.getState(205).history, [expected]);
    assert.deepEqual(events, [{ id: 205, type: "beforeunload", origin: "https://app.example" }]);
    assert.deepEqual(dialogs.recentAlerts(205), [], "the page raised no alert");
    agentDrives = false;
    tab.emit("will-prevent-unload", { preventDefault: () => undefined });
    assert.deepEqual(dialogs.getState(205).history, [expected]);
  });
});

describe("waiting for a page's dialogs to close", () => {
  const promptOn = (tab: ReturnType<typeof makeFakeGuest>) => {
    const event: FakeSyncEvent = { returnValue: undefined };
    tab.ipc.emitSync(GuestProtocol.PREVIEW_SYNC_PROMPT_CHANNEL, event, { message: "name?" });
    return event;
  };

  it("resolves when window.prompt() is answered, after the last queued dialog, and when the guest goes away", async () => {
    const dialogs = createBrowserJavaScriptDialogs();
    const tab = makeFakeGuest(301);
    dialogs.install(tab.guest);
    await dialogs.waitForClose(301).promise;

    const first = promptOn(tab);
    promptOn(tab);
    let closed = false;
    const waiting = dialogs.waitForClose(301).promise.then(() => { closed = true; });
    dialogs.answer(301, { accept: true, promptText: "Ada" });
    await Promise.resolve();
    assert.equal(first.returnValue, "Ada");
    assert.equal(closed, false, "the queued prompt holds the page now");
    dialogs.answer(301, { accept: false });
    await waiting;

    promptOn(tab);
    const gone = dialogs.waitForClose(301).promise;
    tab.destroy();
    await gone;
  });

  it("clears emulation as soon as a synthetic prompt is dismissed, without Page.javascriptDialogClosed", async (t) => {
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const dialogs = createBrowserJavaScriptDialogs();
    const tab = makeFakeGuest(302);
    dialogs.install(tab.guest);
    promptOn(tab);
    const sent: string[] = [];
    let listening = 0;
    const clearing = clearTabEmulation({
      session: { send: async (method: string) => { sent.push(method); return {}; }, onEvent: () => { listening += 1; return () => { listening -= 1; }; } },
      previous: { offline: true },
      preview: "system",
      webContentsId: 302,
      dialogOpen: () => dialogs.hasOpen(302),
      dialogClosed: () => dialogs.waitForClose(302),
    });
    await Promise.resolve();
    assert.deepEqual(sent, [], "the page is held");
    dialogs.answer(302, { accept: false });
    assert.equal(await clearing, "ok");
    assert.ok(sent.length > 0);
    assert.equal(listening, 0);
  });

  it("lists what the browser refused with the page's alerts until the page is left", () => {
    const dialogs = createBrowserJavaScriptDialogs();
    const tab = makeFakeGuest(303);
    dialogs.recordNotice(303, "not installed yet");
    dialogs.install(tab.guest);
    tab.emit("-run-dialog", { dialogType: "alert", messageText: "saved" }, () => undefined);
    noticePopupLimit((id) => (id === "tab-a" ? 303 : null), dialogs, () => undefined)("tab-a", "12 tabs are still open");
    assert.deepEqual(dialogs.recentAlerts(303).map((r) => r.message), ["saved", "[GOAT] The page's new tab or popup was not opened: 12 tabs are still open. Close one, then try again."]);
    assert.equal(dialogs.observedDialog(303)?.message, "saved", "a notice is not a dialog of the page");
    tab.emit("did-start-navigation", { isMainFrame: true, isSameDocument: false });
    assert.deepEqual(dialogs.recentAlerts(303), []);
  });

  it("logs a page's refused popups once, however many it opens", () => {
    const lines: string[] = [];
    const notice = noticePopupLimit(() => null, createBrowserJavaScriptDialogs(), (line) => lines.push(line));
    for (let i = 0; i < 1_000; i += 1) notice("tab-a", "12 tabs are still open");
    for (let i = 0; i < 1_000; i += 1) notice("popup-" + i, "12 tabs are still open");
    assert.equal(lines.filter((line) => line.includes("sourceTabId=tab-a ")).length, 1);
    assert.equal(lines.length, 64);
  });
});

describe("a dialog that outlives the agent's hold on a person's tab", () => {
  it("is shown to the person once, with the queued ones after it, wherever their focus is", () => {
    const shown: string[] = [];
    const answers: Array<(reply: { accept: boolean }) => boolean> = [];
    const dialogs = createBrowserJavaScriptDialogs({
      onPersonDialog: (presentation) => { shown.push(presentation.dialog.message); answers.push(presentation.answer); },
    });
    const { guest, emit } = makeFakeGuest(31);
    // The agent drives the tab, or the window is in the background: nobody is asked.
    dialogs.install(guest, { tabId: "tab", isAgentOrBackground: () => true });
    const settled: boolean[] = [];
    for (const messageText of ["first", "second"]) {
      emit("-run-dialog", { dialogType: "confirm", messageText, defaultPromptText: "" }, (accepted: boolean) => settled.push(accepted));
    }
    assert.deepEqual(shown, []);
    dialogs.giveToPerson(31);
    dialogs.giveToPerson(31);
    assert.deepEqual(shown, ["first"]);
    assert.equal(answers[0]?.({ accept: true }), true);
    assert.deepEqual(shown, ["first", "second"]);
    assert.equal(answers[1]?.({ accept: false }), true);
    assert.deepEqual(settled, [true, false]);
    dialogs.giveToPerson(31);
  });
});
