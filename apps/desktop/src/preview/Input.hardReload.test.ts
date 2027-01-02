import assert from "node:assert/strict";
import { describe, it, mock, type TestContext } from "node:test";
import { calls, makeListenedWebContents, makeTestHostWebContents, makeTestPort } from "../test-fixtures/previewTestkit.ts";
import type { AgentKeyboardShield } from "./AgentKeyboardShield.ts";
import { AGENT_INPUT_ECHO_TTL_MS as ttl, AGENT_INPUT_RELEASE_GRACE_MS as grace, createGuestInput } from "./Input.ts";
import { HUMAN_INPUT_CHANNEL } from "./GuestProtocol.ts";
import { state } from "./automation/testing/automationPorts.test.harness.ts";
import { createTabStore } from "./TabLife.ts";

const pointer = (x: number, y = x) => ({ kind: "pointer", x, y, button: 0 } as const);
function setup(t: TestContext, mode: "keys" | "shielded" | "echo" | "background" | "popup", platform: NodeJS.Platform = "darwin") {
  const { port, clock, setFromId } = makeTestPort(platform);
  const store = createTabStore(port);
  const controllers: string[] = [];
  const background = { value: mode === "background" || mode === "popup" };
  const start = clock.now();
  const wallNow = () => 1_700_000_000_000 + (clock.now() - start);
  const appActions: string[] = [];
  const guestPort = { ...port, windowInBackground: () => background.value, sendAppAction: (action: string) => { appActions.push(action); } };
  const keyboardShield = { shields: () => true, isHeldByAgent: () => true, forget: () => undefined } as unknown as AgentKeyboardShield;
  const input = createGuestInput({ port: guestPort, store, ...(mode === "echo" && { wallNow }), ...(mode === "shielded" && { keyboardShield }) });
  const host = makeTestHostWebContents();
  const { webContents: wc, listeners, ipcListeners } = makeListenedWebContents();
  wc.hostWebContents = host;
  setFromId(() => wc);
  if (mode === "popup") input.subscribePopupController((_id, controller) => controllers.push(controller));
  if (mode === "background" || mode === "echo") {
    store.set("tab", state("tab", {
      webContentsId: wc.id, updatedAt: store.nowIso(),
      navStatus: mode === "echo" ? { kind: "Success", url: "https://example.com/", title: "New" } : { kind: "Idle" },
    }));
    store.subscribe((_id, state) => controllers.push(state.controller));
  }
  t.after(input.attach("tab", wc as unknown as Electron.WebContents));
  const fire = (name: string, event: object) => {
    const listener = listeners.get(name);
    assert.ok(listener, name);
    const preventDefault = mock.fn();
    listener({ preventDefault } as never, event as never);
    return preventDefault.mock.callCount();
  };
  const report = (raw: object) => ipcListeners.get(HUMAN_INPUT_CHANNEL)!({} as never, raw as never);
  return { input, wc, host, controllers, fire, report, background, wallNow, appActions, advance: clock.advance };
}

describe("preview guest hard reload chord", () => {
  const cmd = { meta: true, shift: true };
  const ctrl = { control: true, shift: true };
  function keys(t: TestContext, platform: NodeJS.Platform = "darwin") {
    const { input, host, wc, fire } = setup(t, "keys", platform);
    const press = (over: Partial<Electron.Input>, consumed: number, hard: number) => {
      const count = fire("before-input-event", {
        type: "keyDown", key: "r", code: "KeyR", isAutoRepeat: false, isComposing: false,
        shift: false, control: false, alt: false, meta: false, location: 0, modifiers: [], ...over,
      });
      assert.equal(count, consumed);
      assert.equal(wc.reloadIgnoringCache.mock.callCount(), hard);
    };
    return { input, host, wc, press };
  }
  it("hard-reloads the focused page on Cmd+Shift+R on macOS and keeps the chord away from the app window", t => {
    const { host, wc, press } = keys(t);
    press({ ...cmd, key: "R" }, 1, 1);
    assert.equal(wc.reload.mock.callCount(), 0);
    assert.equal(host.send.mock.callCount(), 0);
    assert.equal(host.focus.mock.callCount(), 0);
    assert.deepEqual(calls(wc.setIgnoreMenuShortcuts), [[true]]);
    press(ctrl, 0, 1);
  });
  it("takes Quit, Hide, Hide Others and Minimize of macOS before the website, but not from an agent", async t => {
    const key = { type: "keyDown", key: "q", code: "", meta: true, control: false, shift: false, alt: false, isAutoRepeat: false };
    const { input, wc, host, fire, appActions } = setup(t, "keys");
    const press = (over: Partial<Electron.Input>) => fire("before-input-event", { ...key, ...over });
    const option = { alt: true, key: "˙", code: "KeyH" };
    for (const over of [{}, { key: "h" }, option, { key: "m" }, { key: "h", isAutoRepeat: true }]) assert.equal(press(over), 1);
    for (const over of [{ key: "b" }, { key: "M", shift: true }, { control: true }, { ...option, code: "KeyQ" }]) assert.equal(press(over), 0);
    await input.withAgentInputInjection("tab", async () => press({}));
    // A forwarded shortcut of the person on the same key comes first, but not in a popup, which cannot forward it.
    input.setForwardedShortcuts([{ command: "sidebar.toggle", shortcut: { key: "m", metaKey: false, ctrlKey: false, shiftKey: false, altKey: false, modKey: true } }]);
    press({ key: "m" });
    assert.equal(host.send.mock.callCount(), 1);
    Object.assign(wc, { hostWebContents: undefined });
    press({ key: "m" });
    Object.assign(wc, { focusedFrame: null });
    press({});
    assert.deepEqual(appActions, ["terminate:", "hide:", "hideOtherApplications:", "performMiniaturize:", "performMiniaturize:"]);
    const heldByAgent = setup(t, "shielded");
    heldByAgent.fire("before-input-event", key);
    assert.deepEqual(heldByAgent.appActions, ["terminate:"]);
    const linux = setup(t, "keys", "linux");
    linux.fire("before-input-event", { ...key, meta: false, control: true });
    assert.deepEqual(linux.appActions, []);
  });
  // Each keydown specifies consumption and cumulative hard reloads.
  const chord = (name: string, platform: NodeJS.Platform, steps: [Partial<Electron.Input>, number, number][], plain = 0) =>
    it(name, t => {
      const { press, wc } = keys(t, platform);
      for (const step of steps) press(...step);
      assert.equal(wc.reload.mock.callCount(), plain);
    });
  for (const platform of ["linux", "win32"] as const) {
    chord(`hard-reloads on Ctrl+Shift+R on ${platform}`, platform, [
      [ctrl, 1, 1], [cmd, 0, 1], [{ ...ctrl, alt: true }, 0, 1],
    ]);
  }
  chord("keeps Cmd+R a plain reload", "darwin", [[{ meta: true }, 1, 0]], 1);
  chord("swallows key repeat without reloading again", "darwin", [
    [cmd, 1, 1], [{ ...cmd, isAutoRepeat: true }, 1, 1],
  ]);
  chord("finds the R key by its code when the layout types a non-Latin letter, and by its letter otherwise", "darwin", [
    [{ ...cmd, key: "ㄱ" }, 1, 1], [{ ...cmd, key: "Process", isComposing: true }, 1, 2],
    [{ ...cmd, key: "p" }, 0, 2], [{ ...cmd, code: "KeyO" }, 1, 3],
  ]);
  it("leaves the chord to a keybinding the person forwarded from the page", t => {
    const { input, host, press } = keys(t);
    input.setForwardedShortcuts([{
      command: "rightPanel.toggle",
      shortcut: { key: "r", metaKey: false, ctrlKey: false, shiftKey: true, altKey: false, modKey: true },
    }]);
    press(cmd, 1, 0);
    assert.deepEqual(calls(host.send), [["desktop:menu-action", "rightPanel.toggle"]]);
  });
  it("lets agent-injected keys through untouched", async t => {
    const { input, press, wc } = keys(t);
    await input.withAgentInputInjection("tab", async () => press(cmd, 0, 0));
    assert.equal(wc.reloadIgnoringCache.mock.callCount(), 0);
  });
});

describe("presses on a guest whose window is in the background (macOS)", () => {
  function mouse(t: TestContext, platform: NodeJS.Platform = "darwin", popup = false) {
    const guest = setup(t, popup ? "popup" : "background", platform);
    const check = (type: string, blocked: boolean, button = "left") =>
      assert.equal(guest.fire("before-mouse-event", { type, button, x: 10, y: 10 }) > 0, blocked, type);
    const delivered = async () => {
      check("mouseDown", false);
      check("mouseUp", false);
    };
    return { ...guest, check, delivered };
  }
  type Press = [event: string, window: "front" | "behind", result: "block" | "deliver", button?: string];
  function local(name: string, steps: Press[], popup = false) {
    it(name, t => {
      const { check, controllers, background } = mouse(t, "darwin", popup);
      for (const [type, window, result, button] of steps) {
        background.value = window === "behind";
        check(type, result === "block", button);
      }
      if (popup) assert.deepEqual(controllers, []);
    });
  }
  local("never reach the page, and count as nobody taking over", [
    ["mouseDown", "behind", "block"], ["mouseUp", "behind", "block"],
    ["contextMenu", "behind", "block", "right"], ["mouseDown", "behind", "block", "back"],
  ], true);
  local("swallows the release of a swallowed press after the window came forward, and nothing after it", [
    ["mouseDown", "behind", "block"], ["mouseUp", "front", "block"],
    ["mouseDown", "front", "deliver"], ["mouseUp", "front", "deliver"],
  ]);
  local("delivers the release of a delivered press, so no button stays down in the page", [
    ["mouseDown", "front", "deliver"], ["mouseUp", "behind", "deliver"],
  ]);
  local("leaves scrolling and moving alone, as macOS does for a window behind another", [
    ["mouseWheel", "behind", "deliver"], ["mouseMove", "behind", "deliver"],
  ]);
  it("guards macOS only", async t => {
    for (const platform of ["win32", "linux"] as const) await mouse(t, platform).delivered();
  });
  it("never holds back the agent's own input", async t => {
    const { input, delivered } = mouse(t);
    await input.withAgentInputInjection("tab", delivered);
  });
  it("never holds back a person on another machine, and keeps their echo for the guest's own report", async t => {
    const { input, check, report, controllers } = mouse(t);
    const settle = input.noteRemoteInput("tab", pointer(10));
    await input.withRemotePointerInput("tab", async () => check("mouseDown", false));
    settle(true);
    report(pointer(10));
    await input.withRemotePointerInput("tab", async () => check("mouseUp", false));
    assert.deepEqual(controllers, []);
  });
  it("lets a remote press go again after a local press whose release was lost", async t => {
    const { input, check, background, delivered } = mouse(t);
    check("mouseDown", true);
    await input.withRemotePointerInput("tab", delivered);
    background.value = false;
    check("mouseUp", false);
  });
});

// Queued reports carry the guest's wall time, even if the main process was busy for the whole echo window.
describe("agent input echoes judged by when the guest saw the input", () => {
  function page(t: TestContext) {
    const guest = setup(t, "echo");
    const click = async (echo: ReturnType<typeof pointer>, duration: number, offset = 0) => {
      return guest.input.withAgentInputInjection("tab", async () => {
        if (offset) guest.advance(offset);
        const sentAt = guest.wallNow();
        guest.advance(duration - offset);
        return { ...echo, sentAt };
      }, { kind: "pointer", echo });
    };
    return { ...guest, click };
  }
  it("absorbs the agent's own click whose report main handled after the echo window closed", async t => {
    const h = page(t);
    const click = await h.click(pointer(120, 60), 5, 3);
    h.advance(ttl + 500);
    h.report(click);
    assert.deepEqual(h.controllers, []);
  });
  it("still counts real human input: another spot, a click after the window, or one from before the agent's input", async t => {
    const late = page(t);
    await late.click(pointer(120, 60), 5);
    late.advance(ttl + 10);
    late.report({ ...pointer(120, 60), sentAt: late.wallNow() });
    assert.deepEqual(late.controllers, ["human"]);

    const elsewhere = page(t);
    const { sentAt } = await elsewhere.click(pointer(120, 60), 5);
    elsewhere.advance(grace + 50);
    elsewhere.report({ ...pointer(400, 300), sentAt: sentAt + 1 });
    assert.equal(elsewhere.controllers.length, 0, "inside pointer grace");
    elsewhere.report({ kind: "key", key: "x", code: "KeyX", sentAt: elsewhere.wallNow() });
    assert.deepEqual(elsewhere.controllers, ["human"]);

    const before = page(t);
    const personAt = before.wallNow();
    before.advance(400);
    await before.input.withAgentInputInjection("tab", async () => before.advance(5), { kind: "pointer" });
    before.report({ ...pointer(10), sentAt: personAt });
    assert.deepEqual(before.controllers, ["human"]);
  });
  it("keeps an expired echo matchable for reports still queued behind another late one", async t => {
    const h = page(t);
    const first = await h.click(pointer(100), 2);
    h.advance(grace + 150);
    const second = await h.click(pointer(300), 2);
    h.advance(ttl + 800);
    h.report(second);
    h.report(first);
    assert.deepEqual(h.controllers, []);
  });
  it("a person's click seen before a matching remote live-view input is not taken as its echo", t => {
    const h = page(t);
    const sentAt = h.wallNow();
    h.advance(100);
    h.input.noteRemoteInput("tab", pointer(50))(true);
    h.advance(100);
    h.report({ ...pointer(50), sentAt });
    assert.deepEqual(h.controllers, ["human"]);
  });
});
