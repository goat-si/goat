import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import { makeListenedWebContents, makeTestHostWebContents, makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { HUMAN_INPUT_CHANNEL } from "./GuestProtocol.ts";
import { createGuestInput } from "./Input.ts";
import { createTabStore } from "./TabLife.ts";

type MouseType = "mouseDown" | "mouseUp" | "mouseMove" | "mouseWheel" | "contextMenu";

const setup = (platform: NodeJS.Platform = "darwin", popup = false) => {
  const kit = makeTestPort(platform);
  let background = true;
  const port = { ...kit.port, windowInBackground: () => background };
  const store = createTabStore(port);
  const input = createGuestInput({ port, store });
  const guest = makeListenedWebContents(42);
  Object.assign(guest.webContents, { hostWebContents: makeTestHostWebContents() });
  kit.setFromId(() => guest.webContents);
  const controllers: string[] = [];
  if (!popup) {
    store.set("tab", {
      tabId: "tab", webContentsId: 42, navStatus: { _tag: "Idle" }, canGoBack: false, canGoForward: false,
      zoomFactor: 1, controller: "none", updatedAt: "2026-11-29T00:00:00.000Z",
    } as never);
    store.subscribe((_id, state) => controllers.push(state.controller));
  } else input.subscribePopupController((_id, controller) => controllers.push(controller));
  const detach = input.attach("tab", guest.webContents as unknown as Electron.WebContents);
  const fire = (type: MouseType, button = "left"): boolean => {
    const preventDefault = mock.fn();
    guest.listeners.get("before-mouse-event")?.({ preventDefault } as never, { type, button, x: 10, y: 10 } as never);
    return preventDefault.mock.callCount() > 0;
  };
  const guestReport = () =>
    guest.ipcListeners.get(HUMAN_INPUT_CHANNEL)?.({} as never, { kind: "pointer", x: 10, y: 10, button: 0 } as never);
  return { input, fire, guestReport, controllers, detach, setBackground: (value: boolean) => { background = value; } };
};

describe("presses on a guest whose window is in the background (macOS)", () => {
  it("never reach the page, and count as nobody taking over", () => {
    const { fire, controllers, detach } = setup("darwin", true);
    assert.equal(fire("mouseDown"), true);
    assert.equal(fire("mouseUp"), true);
    assert.equal(fire("contextMenu", "right"), true);
    assert.equal(fire("mouseDown", "back"), true);
    assert.deepEqual(controllers, []);
    detach();
  });

  it("swallows the release of a swallowed press after the window came forward, and nothing after it", () => {
    const { fire, setBackground, detach } = setup();
    assert.equal(fire("mouseDown"), true);
    setBackground(false);
    assert.equal(fire("mouseUp"), true);
    assert.equal(fire("mouseDown"), false);
    assert.equal(fire("mouseUp"), false);
    detach();
  });

  it("delivers the release of a delivered press, so no button stays down in the page", () => {
    const { fire, setBackground, detach } = setup();
    setBackground(false);
    assert.equal(fire("mouseDown"), false);
    setBackground(true);
    assert.equal(fire("mouseUp"), false);
    detach();
  });

  it("leaves scrolling and moving alone, as macOS does for a window behind another", () => {
    const { fire, detach } = setup();
    assert.equal(fire("mouseWheel"), false);
    assert.equal(fire("mouseMove"), false);
    detach();
  });

  it("guards macOS only", () => {
    for (const platform of ["win32", "linux"] as const) {
      const { fire, detach } = setup(platform);
      assert.equal(fire("mouseDown"), false);
      assert.equal(fire("mouseUp"), false);
      detach();
    }
  });

  it("never holds back the agent's own input", async () => {
    const { input, fire, detach } = setup();
    await input.withAgentInputInjection("tab", async () => {
      assert.equal(fire("mouseDown"), false);
      assert.equal(fire("mouseUp"), false);
    });
    detach();
  });

  it("never holds back a person on another machine, and keeps their echo for the guest's own report", async () => {
    const { input, fire, guestReport, controllers, detach } = setup();
    const settle = input.noteRemoteInput("tab", { kind: "pointer", x: 10, y: 10, button: 0 });
    await input.withRemotePointerInput("tab", async () => { assert.equal(fire("mouseDown"), false); });
    settle(true);
    guestReport();
    await input.withRemotePointerInput("tab", async () => { assert.equal(fire("mouseUp"), false); });
    assert.deepEqual(controllers, [], "the remote press must not read as a local takeover");
    detach();
  });

  it("lets a remote press go again after a local press whose release was lost", async () => {
    const { input, fire, setBackground, detach } = setup();
    assert.equal(fire("mouseDown"), true);
    await input.withRemotePointerInput("tab", async () => {
      assert.equal(fire("mouseDown"), false);
      assert.equal(fire("mouseUp"), false);
    });
    setBackground(false);
    assert.equal(fire("mouseUp"), false, "the lost release is forgotten once a press was delivered");
    detach();
  });
});
