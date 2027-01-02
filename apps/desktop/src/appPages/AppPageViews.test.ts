// discipline-allow: test-bloat-ratio Each case is one way in which an app could cover GOAT, leave its page or take the person's keyboard.
// The rules of main for the pages of apps: what they may load, when they show, and who may move the keyboard.
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { beforeEach, describe, it, mock } from "node:test";
import { debuggerThatMarksInput, PERSON_ACTS } from "../preview/cdpInput.ts";
import type { AutomationPort } from "../preview/automation/AutomationPort.ts";
import { clipToWindow, createAppPageViews, FREE_FOR_MS } from "./AppPageViews.ts";
import { FORGOTTEN_MS, STILL_THERE_MS } from "./personInPage.ts";
import { addressMask, appAddress } from "./appPageAddress.ts";
import { appPageContents } from "./appPageContents.ts";
import { isAppPageUrl } from "./appPageRules.ts";
import { appPageViewsEnabled, APP_PAGE_CLOSE, APP_PAGE_EDGE, APP_PAGE_EVENT, APP_PAGE_FINISH, APP_PAGE_HELLO, APP_PAGE_OPEN, APP_PAGE_PLACE, APP_PAGE_SCHEME, APP_PAGE_TAB_IN } from "./channels.ts";
import { namesApp, servedOp } from "./appPageRelay.ts";
import { joinAutomation } from "./joinAutomation.ts";

const URL_OF_APP = "http://127.0.0.1:4100/api/artifacts/render/abc";
const REQUEST = { page: "goat-app:goat2-local:thr_1:notes", app: "notes", name: "Notes", thread: "goat2-local:thr_1", url: URL_OF_APP, allowForms: false, scheme: "dark" };
const RECT = { x: 10, y: 20, width: 300, height: 200 };

class Contents extends EventEmitter {
  focused = false;
  url = "";
  readonly id: number;
  readonly mainFrame = { url: "", frames: [] };
  readonly send = mock.fn();
  readonly postMessage = mock.fn();
  readonly sendInputEvent = mock.fn();
  constructor(id: number) { super(); this.id = id; }
  isFocused = () => this.focused;
  isDestroyed = () => false;
  focus = mock.fn(() => { this.focused = true; });
  zoom = 1;
  getZoomFactor = () => this.zoom;
  setZoomFactor = (to: number) => { this.zoom = to; };
  setWebRTCIPHandlingPolicy = () => {};
  openWindow: (() => unknown) | undefined;
  setWindowOpenHandler = (handler: () => unknown) => { this.openWindow = handler; };
  loadURL = async (url: string) => { this.url = this.mainFrame.url = url; };
  capturePage = async () => null;
  close = mock.fn();
}

async function setup() {
  const session = Object.assign(new EventEmitter(), {
    setPermissionRequestHandler: mock.fn(), setPermissionCheckHandler: mock.fn(), setDevicePermissionHandler: mock.fn(),
    webRequest: { onBeforeRequest: mock.fn() }, protocol: { handle: mock.fn() },
  });
  const ipcMain = Object.assign(new EventEmitter(), { handlers: new Map<string, (...args: unknown[]) => unknown>(), handle(channel: string, handler: (...args: unknown[]) => unknown) { this.handlers.set(channel, handler); } });
  const owner = new Contents(1), page = new Contents(7);
  owner.focused = true;
  const view = { webContents: page, visible: false, setVisible(on: boolean) { this.visible = on; if (!on) page.focused = false; }, setBounds: mock.fn() };
  const win = Object.assign(new EventEmitter(), { isFocused: () => win.focused as boolean, focused: true, contentView: { addChildView: () => {}, removeChildView: () => {}, getBounds: () => ({ x: 0, y: 0, width: 800, height: 600 }) } });
  const manage = { setMainWindow: mock.fn(), createTab: async () => {}, registerWebview: mock.fn(async (_tab: string, _contents: number) => {}), closeTab: mock.fn(async () => {}), subscribeStateChanges: mock.fn((_listener: (tabId: string, state: { controller: string }) => void) => () => {}), passShortcut: mock.fn(), setZoomFactor: mock.fn(async (_tab: string, _zoom: number, _isExact?: boolean) => {}) };
  const { stepStarts } = createAppPageViews({
    session, ipcMain, applicationUrl: "goat2://app/", preload: "/preload.cjs", makeView: () => view, windowOf: () => win,
    trustedInvoke: (event: { sender: unknown }) => event.sender === owner, manage: () => manage, log: () => {},
  } as unknown as Parameters<typeof createAppPageViews>[0]);
  const open = async (sender: Contents, request: object = REQUEST) => {
    const isOpen = await ipcMain.handlers.get(APP_PAGE_OPEN)!({ sender }, request);
    // The page is there before its agent has it.
    await new Promise(setImmediate);
    return isOpen;
  };
  const place = (free: boolean, sender = owner, keyboard = false, scheme = "dark") => ipcMain.emit(APP_PAGE_PLACE, { sender }, { page: REQUEST.page, rect: RECT, free, keyboard, scheme });
  const loads = (details: object) => {
    let cancelled: unknown;
    session.webRequest.onBeforeRequest.mock.calls[0]!.arguments[0]({ webContentsId: page.id, ...details }, (answer: { cancel: boolean }) => { cancelled = answer.cancel; });
    return !cancelled;
  };
  return { stepStarts, session, ipcMain, owner, page, view, win, manage, open, place, loads, shellFrame: page.mainFrame };
}

it("the pages of apps get views only with the switch, and never on Windows", () => {
  const on = { GOAT2_APP_PAGE_VIEWS: "1" };
  assert.deepEqual([appPageViewsEnabled(on, "darwin"), appPageViewsEnabled(on, "linux"), appPageViewsEnabled(on, "win32"), appPageViewsEnabled({}, "darwin")], [true, true, false, false]);
});

describe("the pages of apps", () => {
  let now: Awaited<ReturnType<typeof setup>>;
  beforeEach(async () => { now = await setup(); });

  it("open only for GOAT's own window, and only what this computer's host serves as an app", async () => {
    assert.equal(await now.open(now.page), false);
    for (const url of ["https://example.com/", "http://127.0.0.1:4100/api/settings", "http://u:p@127.0.0.1:4100/api/artifacts/render/abc", "file:///etc/passwd"]) {
      assert.equal(isAppPageUrl(url), false, url);
      assert.equal(await now.open(now.owner, { ...REQUEST, url }), false, url);
    }
    assert.equal(await now.open(now.owner), true);
  });

  it("load nothing but the app itself, and get no window, download or permission", async () => {
    await now.open(now.owner);
    assert.equal(now.loads({ resourceType: "mainFrame", url: now.page.url }), true);
    assert.equal(now.loads({ resourceType: "subFrame", url: URL_OF_APP }), true);
    for (const details of [{ resourceType: "xhr", url: URL_OF_APP }, { resourceType: "image", url: "https://example.com/a.png" }, { resourceType: "subFrame", url: "https://example.com/" }, { resourceType: "mainFrame", url: URL_OF_APP }, { resourceType: "subFrame", url: URL_OF_APP, webContentsId: 99 }])
      assert.equal(now.loads(details), false, JSON.stringify(details));
    const preventDefault = mock.fn();
    now.session.emit("will-download", { preventDefault });
    assert.equal(preventDefault.mock.callCount(), 1);
    assert.deepEqual(now.page.openWindow?.(), { action: "deny" });
    now.session.setPermissionRequestHandler.mock.calls[0]!.arguments[0](now.page, "media", (granted: boolean) => assert.equal(granted, false));
    // The app is loaded once. Its frame goes nowhere after that.
    const goes = (url: string) => { let stopped = false; now.page.emit("will-frame-navigate", { url, isMainFrame: false, preventDefault: () => { stopped = true; } }); return !stopped; };
    assert.deepEqual([goes(URL_OF_APP), goes(URL_OF_APP), goes("https://example.com/")], [true, false, false]);
  });

  it("show only while GOAT's window keeps saying that nothing lies over them", async (t) => {
    t.mock.timers.enable({ apis: ["setTimeout"] });
    await now.open(now.owner);
    assert.equal(now.view.visible, false, "not before the window said so");
    now.place(true, now.page);
    assert.equal(now.view.visible, false, "nobody else can say so");
    now.place(true);
    assert.equal(now.view.visible, true);
    now.place(false);
    assert.equal(now.view.visible, false);
    now.place(true);
    t.mock.timers.tick(FREE_FOR_MS - 1);
    now.place(true);
    t.mock.timers.tick(FREE_FOR_MS - 1);
    assert.equal(now.view.visible, true);
    t.mock.timers.tick(1);
    assert.equal(now.view.visible, false, "a window that hangs says nothing");
  });

  it("stay inside the panel and the window", () => {
    const size = { width: 800, height: 600 };
    assert.deepEqual(clipToWindow({ x: 10.2, y: 20.7, width: 100.5, height: 50 }, 1, size), { x: 11, y: 21, width: 99, height: 49 });
    assert.deepEqual(clipToWindow({ x: -50, y: 500, width: 2_000, height: 500 }, 1, size), { x: 0, y: 500, width: 800, height: 100 });
    assert.deepEqual(clipToWindow({ x: 10, y: 10, width: 100, height: 100 }, 1.5, size), { x: 15, y: 15, width: 150, height: 150 });
    assert.equal(clipToWindow({ x: 900, y: 0, width: 100, height: 100 }, 1, size), null);
  });

  it("take the person in and out by Tab, and never by the Tab of an agent", async () => {
    await now.open(now.owner);
    const tabIn = () => now.ipcMain.emit(APP_PAGE_TAB_IN, { sender: now.owner }, REQUEST.page, false);
    const edge = (way: "in" | "out", senderFrame: object = now.shellFrame) => now.ipcMain.emit(APP_PAGE_EDGE, { sender: now.page, senderFrame }, { way, backward: false });
    const movedOut = () => now.owner.send.mock.calls.some((call) => (call.arguments[0] === APP_PAGE_EVENT && (call.arguments[1] as { type: string }).type === "tabOut"));
    tabIn();
    assert.equal(now.page.focus.mock.callCount(), 0, "not into a page that is not on screen");
    now.place(true);
    // The focus of an agent is emulated, so the page has no real one.
    edge("out");
    assert.equal(now.owner.focus.mock.callCount(), 0);
    assert.equal(movedOut(), false);
    tabIn();
    assert.equal(now.page.focused, true);
    edge("out");
    assert.equal(movedOut(), false, "the person has the focus in the page, and the agent pressed Tab");
    edge("in");
    assert.deepEqual(now.page.sendInputEvent.mock.calls.map((call) => (call.arguments[0] as { type: string }).type), ["keyDown", "keyUp"]);
    now.page.emit("before-input-event", {}, { type: "keyDown", key: "Tab" });
    edge("out", { url: URL_OF_APP });
    assert.equal(movedOut(), false, "the app itself cannot say so");
    edge("out");
    assert.equal(now.owner.focus.mock.callCount(), 1);
    assert.equal(movedOut(), true);
    now.place(false);
  });

  it("put the person first in the middle of whatever an agent sends", async () => {
    await now.open(now.owner);
    const acts: string[] = [];
    now.page.on(PERSON_ACTS, ({ kind }: { readonly kind: string }) => acts.push(kind));
    const key = (type: string, name = "a") => now.page.emit("before-input-event", {}, { type, key: name });
    const press = (type: string) => now.page.emit("before-mouse-event", {}, { type });
    const debuggee = debuggerThatMarksInput({ id: now.page.id, getType: () => "window", debugger: { sendCommand: (method: string) => { if (method === "Input.dispatchKeyEvent") key("keyDown"), key("keyUp"); else press("mouseDown"); return Promise.resolve(); } } as unknown as Electron.Debugger });
    const sent = [debuggee.sendCommand("Input.dispatchKeyEvent"), debuggee.sendCommand("Input.dispatchMouseEvent")];
    assert.deepEqual(acts, [], "all of this is the agent's");
    press("mouseMove");
    for (const name of ["Meta", "Shift", "NumLock"]) key("keyDown", name), key("keyUp", name);
    const h = (type: string, meta: boolean) => now.page.emit("before-input-event", {}, { type, key: "h", code: "KeyH", meta });
    for (const isHeldLonger of [true, false]) h("keyDown", true), h("keyUp", isHeldLonger);
    h("keyDown", true), now.page.emit("blur");
    assert.deepEqual(acts, [], "they go to another program, or hide GOAT");
    h("keyUp", false);
    assert.deepEqual(acts.splice(0), ["pointer", "key"], "a letter for the input method, once GOAT is back");
    key("keyDown"), press("mouseDown");
    assert.deepEqual(acts, ["pointer", "key", "pointer"]);
    key("keyUp");
    assert.deepEqual(acts.slice(3), ["pointer", "key"], "all that macOS shows of a key that its input method takes");
    await Promise.all(sent);
  });

  it("keep agents away as long as the cursor of the person stands in a text", async (t) => {
    t.mock.timers.enable({ apis: ["setInterval", "Date"] });
    await now.open(now.owner);
    let answer: () => Promise<unknown> = async () => true;
    Object.assign(now.page, { focusedFrame: { executeJavaScript: () => answer() } });
    const acts = mock.fn();
    now.page.on(PERSON_ACTS, acts);
    const later = async () => {
      acts.mock.resetCalls();
      for (let n = 0; n < 2; n += 1) {
        t.mock.timers.tick(STILL_THERE_MS);
        await new Promise(setImmediate);
      }
      return acts.mock.callCount();
    };
    // As the code for agents answers to what the person does.
    const controlled = (controller: string) => now.manage.subscribeStateChanges.mock.calls[0]!.arguments[0](JSON.stringify(["goat2-local", "thr_1", null, "app:notes"]), { controller });
    now.owner.focused = false;
    now.page.emit("before-mouse-event", {}, { type: "mouseDown" });
    controlled("human");
    answer = async () => false;
    assert.equal(await later(), 0, "the app opens its text a moment after the press");
    answer = async () => true;
    assert.equal(await later(), 2, "they think");
    now.win.focused = false;
    assert.equal(await later(), 2, "they look something up in another program");
    now.owner.focused = true;
    assert.equal(await later(), 0, "they are back in GOAT");
    now.owner.focused = false;
    now.page.emit("focus");
    assert.equal(await later(), 2, "a dialog gave them the keyboard back");
    assert.equal(now.stepStarts("goat2-local:thr_1", "app:notes"), undefined, "a step that is refused beside them is none");
    // A notice covers the page for a moment.
    now.place(false);
    now.page.emit("focus");
    t.mock.timers.tick(FORGOTTEN_MS);
    assert.equal(await later(), 0, "nobody was there for a long time");
    now.page.emit("before-input-event", {}, { type: "keyUp", key: "한" });
    assert.equal(await later(), 2, "and they type again");
    answer = async () => false;
    controlled("none");
    assert.equal(await later(), 0, "their press closed the text");
    now.page.emit("before-mouse-event", {}, { type: "mouseDown" });
    assert.equal(await later(), 0, "the press alone holds nobody");
    answer = () => new Promise(() => {});
    now.page.emit("before-mouse-event", {}, { type: "mouseDown" });
    assert.equal(await later(), 1, "a busy page has not answered yet");
    answer = async () => false;
    for (let n = 0; n < 4; n += 1) await later();
    assert.equal(await later(), 0, "one that never answers is asked again");
    controlled("human");
    let late: (isInText: boolean) => void = () => {};
    answer = () => new Promise((resolve) => { late = resolve; });
    now.page.emit("before-mouse-event", {}, { type: "mouseDown" });
    await later();
    late(false);
    await new Promise(setImmediate);
    assert.equal(await later(), 0, "a slow page whose button was pressed");
    controlled("none");
    late(false);
    await new Promise(setImmediate);
    now.page.emit("focus");
    now.stepStarts("goat2-local:thr_1", "app:notes")!();
    answer = async () => true;
    assert.equal(await later(), 0, "an agent's own cursor does not keep it out");
    now.owner.focused = true;
    await later();
    now.stepStarts("goat2-local:thr_1", "app:notes")!();
    now.owner.focused = false;
    now.page.emit("focus");
    assert.equal(await later(), 0, "the agent has moved the cursor since");
  });

  it("have the person again who comes back from another program, if they were in the page before", async () => {
    await now.open(now.owner);
    now.place(true);
    const goesAndComes = () => {
      now.win.emit("blur");
      // Electron gives the focus to GOAT's own document first.
      now.owner.emit("focus");
      now.win.emit("focus");
    };
    goesAndComes();
    assert.equal(now.page.focus.mock.callCount(), 0, "the person was in GOAT");
    now.page.emit("focus");
    goesAndComes();
    assert.equal(now.page.focus.mock.callCount(), 1);
    now.page.emit("focus");
    now.owner.emit("focus");
    goesAndComes();
    assert.equal(now.page.focus.mock.callCount(), 1, "the person had gone back to GOAT");
    now.page.emit("focus");
    now.win.emit("blur");
    now.owner.emit("focus");
    now.owner.emit("before-mouse-event", {}, { type: "mouseDown" });
    now.win.emit("focus");
    assert.equal(now.page.focus.mock.callCount(), 1, "they come back with a press into GOAT");
    now.page.emit("focus");
    now.win.focused = false;
    now.win.emit("blur");
    now.place(false, now.owner, true);
    now.win.focused = true;
    now.owner.emit("focus");
    now.win.emit("focus");
    assert.equal(now.page.focus.mock.callCount(), 1, "a dialog that opened meanwhile waits for the keyboard");
    // The person is in this one, and the first page is out of sight.
    await now.open(now.owner, { ...REQUEST, page: REQUEST.page + ":second" });
    now.page.emit("focus");
    now.win.focused = false;
    now.win.emit("blur");
    now.place(false, now.owner, true);
    now.win.focused = true;
    now.owner.emit("focus");
    now.win.emit("focus");
    assert.equal(now.page.focus.mock.callCount(), 2, "a page that is not theirs has no say");
  });

  it("are light or dark as GOAT, from the first moment and after every change", async () => {
    await now.open(now.owner);
    const shell: Response = now.session.protocol.handle.mock.calls[0]!.arguments[1]({ url: now.page.url });
    assert.match(await shell.text(), /:root\{color-scheme:dark\}/);
    const told = () => now.page.send.mock.calls.filter(({ arguments: [channel] }) => channel === APP_PAGE_SCHEME).map((call) => call.arguments[1]);
    now.place(true);
    assert.deepEqual(told(), [], "it is dark already");
    // The menu that switches it can lie over the page.
    for (const scheme of ["light", "light", "dark"]) now.place(false, now.owner, false, scheme);
    assert.deepEqual(told(), ["light", "dark"]);
  });

  it("have exactly the zoom of GOAT's window", async () => {
    await now.open(now.owner);
    now.owner.zoom = 1.2;
    now.place(true);
    assert.deepEqual(now.manage.setZoomFactor.mock.calls.at(-1)!.arguments.slice(1), [1.2, true]);
    assert.equal(now.page.zoom, 1.2, "also when another page changed it behind the back of the code for agents");
  });

  it("give the keyboard back to GOAT when it needs it, and not for a passing notice", async () => {
    await now.open(now.owner);
    now.place(true);
    now.page.focused = true;
    now.place(false);
    assert.deepEqual([now.view.visible, now.page.focused], [false, true], "Electron takes the focus from a view that it hides");
    assert.equal(now.owner.focus.mock.callCount(), 0);
    now.win.focused = false;
    now.place(false, now.owner, true);
    assert.equal(now.owner.focus.mock.callCount(), 0, "not while the person is in another program");
    now.win.focused = true;
    now.ipcMain.emit(APP_PAGE_EDGE, { sender: now.page, senderFrame: now.shellFrame }, { way: "out", backward: false });
    assert.equal(now.owner.focus.mock.callCount(), 0);
    now.place(false, now.owner, true);
    assert.equal(now.owner.focus.mock.callCount(), 1);
    now.place(true);
    now.page.focused = true;
    now.place(true);
    assert.equal(now.owner.focus.mock.callCount(), 1, "the person goes on in the page that is free");
    now.place(true, now.owner, true);
    assert.equal(now.owner.focus.mock.callCount(), 2, "until a command of GOAT wants the keyboard");
    const goBack = () => now.ipcMain.emit(APP_PAGE_PLACE, { sender: now.owner }, { page: REQUEST.page, rect: RECT, free: true, keyboard: false, scheme: "dark", back: true });
    now.page.focused = now.owner.focused = false;
    goBack();
    assert.equal(now.page.focused, false, "not out of another place");
    now.owner.focused = true;
    goBack();
    assert.equal(now.page.focused, true, "a dialog gives it back");
  });

  it("let the person out by Tab also while a notice covers them", async () => {
    await now.open(now.owner);
    now.page.focused = true;
    now.page.emit("before-input-event", {}, { type: "keyDown", key: "Tab" });
    now.ipcMain.emit(APP_PAGE_EDGE, { sender: now.page, senderFrame: now.shellFrame }, { way: "out", backward: false });
    assert.equal(now.owner.focus.mock.callCount(), 1);
  });

  it("end with GOAT's window, and leave the agent the page that is still there", async () => {
    await now.open(now.owner);
    await now.open(now.owner, { ...REQUEST, page: REQUEST.page + ":second" });
    const bound = () => now.manage.registerWebview.mock.callCount();
    assert.equal(bound(), 2);
    now.ipcMain.emit(APP_PAGE_CLOSE, { sender: now.owner }, REQUEST.page + ":second");
    await new Promise(setImmediate);
    assert.equal(bound(), 3, "the first one is back");
    assert.equal(now.page.close.mock.callCount(), 1);
    assert.equal(now.manage.setMainWindow.mock.callCount(), 1);
    now.owner.emit("did-navigate");
    await new Promise(setImmediate);
    assert.equal(now.page.close.mock.callCount(), 2);
    assert.equal(bound(), 3);
    // Electron answers nothing about a window that is gone, not even its id.
    await now.open(now.owner);
    now.owner.isDestroyed = () => true;
    Object.defineProperty(now.owner, "id", { get: () => { throw new TypeError("Object has been destroyed"); } });
    now.owner.emit("destroyed");
    assert.equal(now.page.close.mock.callCount(), 3);
  });

  it("leave the agent the page that goes on while another one of its thread finishes", async () => {
    const second = REQUEST.page + ":second";
    await now.open(now.owner);
    await now.open(now.owner, { ...REQUEST, page: second });
    const finish = async (page: string, finishing: boolean, sender = now.owner) => { now.ipcMain.emit(APP_PAGE_FINISH, { sender }, page, finishing); await new Promise(setImmediate); };
    const steps = () => { now.owner.send.mock.resetCalls(); now.stepStarts("goat2-local:thr_1", "app:notes")?.(); return now.owner.send.mock.calls.map((call) => { const { page, type } = call.arguments[1] as { page: string; type: string }; return [page, type]; }); };
    assert.deepEqual(steps(), [[second, "stepStarts"], [second, "stepEnds"]]);
    await finish(second, true, now.page);
    assert.equal(now.manage.closeTab.mock.callCount(), 1, "only GOAT's window says so");
    await finish(second, true);
    assert.equal(steps()[0]![0], REQUEST.page);
    await finish(REQUEST.page, true);
    assert.equal(steps()[0]![0], second, "the last one stays, and the host lets nobody act there");
    assert.equal(now.stepStarts("goat2-local:thr_2", "app:notes"), undefined);
  });

  it("tell GOAT's window once when the person comes in between an agent's steps", async () => {
    await now.open(now.owner);
    const key = () => now.page.emit("before-input-event", {}, { type: "keyDown", key: "a" });
    const told = () => now.owner.send.mock.calls.map((call) => (call.arguments[1] as { type: string }).type);
    const ends = now.stepStarts("goat2-local:thr_1", "app:notes")!;
    key(), key();
    ends();
    key();
    assert.deepEqual(told(), ["stepStarts", "personActs", "stepEnds"]);
  });

  it("pass the shortcuts of GOAT, also from a page that no agent can reach", async () => {
    const press = () => now.page.emit("before-input-event", { preventDefault() {} }, { type: "keyDown", key: "b", control: true, meta: false });
    const passed = () => now.manage.passShortcut.mock.callCount();
    await now.open(now.owner, { ...REQUEST, page: "goat-app:apps-page:notes", thread: null });
    press();
    assert.equal(passed(), 1, "the full tab of an app");
    assert.equal(now.manage.registerWebview.mock.callCount(), 0);
  });

  it("give the port of an app to GOAT's window only from the document around the app", async () => {
    await now.open(now.owner);
    const hello = (senderFrame: object) => { const port = { close: mock.fn() }; now.ipcMain.emit(APP_PAGE_HELLO, { sender: now.page, senderFrame, ports: [port] }, { bridges: [] }); return port.close.mock.callCount(); };
    assert.equal(hello({ url: now.page.url }), 1, "a frame that only has the same address");
    assert.equal(now.owner.postMessage.mock.callCount(), 0);
    assert.equal(hello(now.shellFrame), 0);
    assert.equal(now.owner.postMessage.mock.callCount(), 1);
  });
});

describe("what an agent gets of the page of an app", () => {
  const inApp = { tabRef: { tabId: JSON.stringify(["env", "thr_1", null, "app:notes"]) } };

  it("is to look and to use the mouse and the keyboard", () => {
    const allowed = ["observe", "click", "drag", "type_text", "press_key", "screenshot"];
    const refused = ["navigate", "reload_tab", "close", "tab_evaluate", "fill_secret", "some_later_op"];
    const known = new Set([...allowed, ...refused]);
    for (const op of allowed) assert.equal(servedOp({ op, ...inApp }, known), op);
    for (const op of refused) {
      assert.equal(servedOp({ op, ...inApp }, known), null, op);
      assert.equal(servedOp({ op, tabId: "app:notes" }, known), null, op);
      assert.equal(servedOp({ op, tabId: "tab_1" }, known), op, op + " in a browser tab");
    }
    assert.equal(servedOp({ op: "unknown", tabId: "tab_1" }, known), null);
    // A second id does not hide the first.
    assert.equal(servedOp({ op: "tab_evaluate", tabId: "tab_1", ...inApp }, known), null);
    assert.deepEqual([inApp, {}, "app:notes", { tabId: "[broken" }].map(namesApp), [true, false, false, false]);
  });

  it("is the app's name in place of the host's address, and nothing that loosens its rules", async () => {
    const loads = mock.fn(), opens = mock.fn();
    const secret = "http://127.0.0.1:4100/api/artifacts/render/secret";
    const frames = { frameTree: { frame: { url: "goat2://app/app-page?key" }, childFrames: [{ frame: { url: secret } }] }, text: "see <" + secret + "> and https://example.com/a" };
    const real = { id: 7, getURL: () => "goat2://app/app-page?key", getTitle: () => "", session: { cookies: {} }, loadURL: loads, reload: loads, reloadIgnoringCache: loads, setWindowOpenHandler: opens, isFocused(): boolean { return this === real; }, debugger: { sendCommand: async () => structuredClone(frames), on: () => {}, isAttached: () => true } };
    const url = appAddress("notes");
    const owner = new Contents(1) as unknown as Electron.WebContents;
    const shown = appPageContents(real as unknown as Electron.WebContents, { owner, url, title: "Notes", mask: addressMask(["goat2://app/app-page", "http://127.0.0.1:4100/"], url) });
    assert.deepEqual([shown.id, shown.getURL(), shown.getTitle(), shown.hostWebContents === owner, shown.isFocused()], [7, url, "Notes", true, true]);
    const said = JSON.stringify(await shown.debugger.sendCommand("Page.getFrameTree"));
    assert.ok(!said.includes("127.0.0.1") && !said.includes("secret") && !said.includes("app-page"), said);
    assert.ok(said.includes("see <" + url + "> and https://example.com/a"), said);
    await shown.loadURL("https://example.com/");
    shown.reload();
    shown.reloadIgnoringCache();
    shown.setWindowOpenHandler(() => ({ action: "allow" }));
    assert.deepEqual([loads.mock.callCount(), opens.mock.callCount(), "cookies" in shown.session], [0, 0, false]);
  });

  it("goes to the port of the pages only when a call names one", async () => {
    const source = (name: string) => {
      const calls: string[] = [];
      const note = (what: string, answer?: unknown) => (...args: unknown[]) => { calls.push(what); void args; return answer; };
      const port = { epoch: "e", observe: note("observe", name), claimPersonTab: note("claim", name), listTabs: note("list", name), receipt: (id: string) => ({ kind: id === name ? "ok" : "unknown" }), subscribe: () => note("off"), dispose: note("dispose"), releaseClaimedTabs: note("release", name === "apps") };
      return { calls, epoch: "e", portFor: (_threadKey: string) => port as unknown as AutomationPort };
    };
    const browser = source("browser"), apps = source("apps");
    const steps: string[] = [];
    const stepStarts = (threadKey: string, page: string) => { steps.push(threadKey + " " + page); return () => steps.push("done"); };
    const port = joinAutomation(browser, apps, stepStarts).portFor("thr_1") as unknown as Record<string, (...args: unknown[]) => unknown>;
    assert.equal(port["observe"]!({ tabId: inApp.tabRef.tabId }), "apps");
    assert.equal(port["observe"]!({ tabId: "tab_1" }), "browser");
    assert.equal(port["claimPersonTab"]!("request", { tabId: "app:notes" }), "apps");
    assert.equal(port["listTabs"]!(), "browser");
    for (const request of [{ op: "set_value", ...inApp }, { op: "observe", ...inApp }, { op: "click", tabRef: { tabId: "tab_1" } }]) (port["stepStarts"]!(request) as (() => void) | undefined)?.();
    assert.deepEqual(steps, ["thr_1 app:notes", "done"]);
    assert.deepEqual([port["receipt"]!("apps"), port["receipt"]!("browser"), port["receipt"]!("else")], [{ kind: "ok" }, { kind: "ok" }, { kind: "unknown" }]);
    assert.equal(port["releaseClaimedTabs"]!("run"), true);
    (port["subscribe"]!(() => undefined) as () => void)();
    port["dispose"]!();
    for (const { calls } of [browser, apps]) assert.deepEqual(calls.slice(-3), ["release", "off", "dispose"]);
  });
});
