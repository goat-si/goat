// Cmd+Shift+R (macOS) / Ctrl+Shift+R (Windows, Linux) pressed while a Browser tab's page has focus hard-reloads that page
// (reloadIgnoringCache) and never reaches the app's View > Force Reload, which reloads the whole GOAT window.
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import { createGuestInput } from "./Input.ts";
import { createTabStore } from "./TabLife.ts";
import { calls, makeListenedWebContents, makeTestHostWebContents, makeTestPort } from "../test-fixtures/previewTestkit.ts";

const keyDown = (over: Partial<Electron.Input>): Electron.Input =>
  ({
    type: "keyDown",
    key: "r",
    code: "KeyR",
    isAutoRepeat: false,
    isComposing: false,
    shift: false,
    control: false,
    alt: false,
    meta: false,
    location: 0,
    modifiers: [],
    ...over,
  }) as Electron.Input;

const attachGuest = (platform: NodeJS.Platform) => {
  const kit = makeTestPort(platform);
  const input = createGuestInput({ port: kit.port, store: createTabStore(kit.port) });
  const host = makeTestHostWebContents();
  const guest = makeListenedWebContents(42);
  Object.assign(guest.webContents, { hostWebContents: host });
  kit.setFromId(() => guest.webContents);
  const detach = input.attach("tab_hard_reload", guest.webContents as unknown as Electron.WebContents);
  const beforeInput = guest.listeners.get("before-input-event");
  assert.ok(beforeInput, "before-input-event listener must be registered");
  const press = (over: Partial<Electron.Input>) => {
    const preventDefault = mock.fn();
    beforeInput({ preventDefault } as never, keyDown(over) as never);
    return preventDefault.mock.callCount();
  };
  return { input, host, guest, detach, press };
};

describe("preview guest hard reload chord", () => {
  it("hard-reloads the focused page on Cmd+Shift+R on macOS and keeps the chord away from the app window", () => {
    const { host, guest, detach, press } = attachGuest("darwin");
    assert.equal(press({ key: "R", meta: true, shift: true }), 1, "the chord is consumed before the page and the app menu");
    assert.equal(guest.webContents.reloadIgnoringCache.mock.callCount(), 1);
    assert.equal(guest.webContents.reload.mock.callCount(), 0);
    // The app's Force Reload never runs: nothing is sent to or focused in the host window, and the guest keeps
    // ignoring application menu shortcuts (attach set it once; no later call turned it off).
    assert.equal(host.send.mock.callCount(), 0);
    assert.equal(host.focus.mock.callCount(), 0);
    assert.deepEqual(calls(guest.webContents.setIgnoreMenuShortcuts), [[true]]);
    // Ctrl+Shift+R is not the macOS chord.
    assert.equal(press({ control: true, shift: true }), 0);
    assert.equal(guest.webContents.reloadIgnoringCache.mock.callCount(), 1);
    detach();
  });

  for (const platform of ["linux", "win32"] as const) {
    it(`hard-reloads on Ctrl+Shift+R on ${platform}`, () => {
      const { guest, detach, press } = attachGuest(platform);
      assert.equal(press({ control: true, shift: true }), 1);
      assert.equal(guest.webContents.reloadIgnoringCache.mock.callCount(), 1);
      assert.equal(press({ meta: true, shift: true }), 0);
      assert.equal(press({ control: true, shift: true, alt: true }), 0);
      assert.equal(guest.webContents.reloadIgnoringCache.mock.callCount(), 1);
      assert.equal(guest.webContents.reload.mock.callCount(), 0);
      detach();
    });
  }

  it("keeps Cmd+R a plain reload", () => {
    const { guest, detach, press } = attachGuest("darwin");
    assert.equal(press({ meta: true }), 1);
    assert.equal(guest.webContents.reload.mock.callCount(), 1);
    assert.equal(guest.webContents.reloadIgnoringCache.mock.callCount(), 0);
    detach();
  });

  it("swallows key repeat without reloading again", () => {
    const { guest, detach, press } = attachGuest("darwin");
    assert.equal(press({ meta: true, shift: true }), 1);
    assert.equal(press({ meta: true, shift: true, isAutoRepeat: true }), 1, "a held chord must not fall through to the app");
    assert.equal(guest.webContents.reloadIgnoringCache.mock.callCount(), 1);
    detach();
  });

  it("finds the R key by its code when the layout types a non-Latin letter, and by its letter otherwise", () => {
    const { guest, detach, press } = attachGuest("darwin");
    // Korean 2-set: the R key types ㄱ.
    assert.equal(press({ key: "ㄱ", code: "KeyR", meta: true, shift: true }), 1);
    // Mid-composition the Cmd chord still wins, as the refresh chord does.
    assert.equal(press({ key: "Process", code: "KeyR", meta: true, shift: true, isComposing: true }), 1);
    assert.equal(guest.webContents.reloadIgnoringCache.mock.callCount(), 2);
    // Dvorak: the key at KeyR types p, and the key that types r sits at KeyO.
    assert.equal(press({ key: "p", code: "KeyR", meta: true, shift: true }), 0);
    assert.equal(press({ key: "r", code: "KeyO", meta: true, shift: true }), 1);
    assert.equal(guest.webContents.reloadIgnoringCache.mock.callCount(), 3);
    detach();
  });

  it("leaves the chord to a keybinding the person forwarded from the page", () => {
    const { input, host, guest, detach, press } = attachGuest("darwin");
    input.setForwardedShortcuts([
      {
        command: "rightPanel.toggle",
        shortcut: { key: "r", metaKey: false, ctrlKey: false, shiftKey: true, altKey: false, modKey: true },
      },
    ]);
    assert.equal(press({ meta: true, shift: true }), 1);
    assert.deepEqual(calls(host.send), [["desktop:menu-action", "rightPanel.toggle"]]);
    assert.equal(guest.webContents.reloadIgnoringCache.mock.callCount(), 0);
    detach();
  });

  it("lets agent-injected keys through untouched", async () => {
    const { input, guest, detach, press } = attachGuest("darwin");
    await input.withAgentInputInjection("tab_hard_reload", async () => {
      assert.equal(press({ meta: true, shift: true }), 0);
    });
    assert.equal(guest.webContents.reloadIgnoringCache.mock.callCount(), 0);
    detach();
  });
});
