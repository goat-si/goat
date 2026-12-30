import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  createFullscreenExitController,
  isGoatDeepLinkSchemeUrl,
  type FullscreenGuestContentsLike,
  type FullscreenWindowLike,
} from "./fullscreenExit.ts";

class FakeContents implements FullscreenGuestContentsLike {
  destroyed = false;
  readonly scripts: string[] = [];
  readonly listeners = new Map<string, Array<(...args: unknown[]) => void>>();
  isDestroyed() {
    return this.destroyed;
  }
  executeJavaScript(code: string) {
    this.scripts.push(code);
    return Promise.resolve(undefined);
  }
  on(event: string, listener: (...args: unknown[]) => void) {
    this.listeners.set(event, [...(this.listeners.get(event) ?? []), listener]);
    return this;
  }
  emit(event: string, ...args: unknown[]) {
    for (const listener of this.listeners.get(event) ?? []) listener(...args);
  }
}

/** Carries BrowserWindow's OS fullscreen setters so a test sees they are never called. */
class FakeWindow implements FullscreenWindowLike {
  destroyed = false;
  fullScreen = true;
  simpleFullScreen = true;
  readonly osFullscreenCalls: string[] = [];
  readonly webContents = new FakeContents();
  isDestroyed() {
    return this.destroyed;
  }
  isFullScreen() {
    return this.fullScreen;
  }
  setFullScreen(flag: boolean) {
    this.osFullscreenCalls.push(`setFullScreen(${flag})`);
    this.fullScreen = flag;
  }
  isSimpleFullScreen() {
    return this.simpleFullScreen;
  }
  setSimpleFullScreen(flag: boolean) {
    this.osFullscreenCalls.push(`setSimpleFullScreen(${flag})`);
    this.simpleFullScreen = flag;
  }
}

describe("isGoatDeepLinkSchemeUrl", () => {
  it("matches every GOAT scheme case-insensitively and nothing else", () => {
    for (const url of ["goat://threads/t-1", "GOAT2://settings", "goat2-dev://threads/a", "goat2-nightly://x", "goat2-preview://x", "goat-thread://v1/t", "go\u0000at://a\nb", " goat://a"]) {
      assert.equal(isGoatDeepLinkSchemeUrl(url), true, url);
    }
    for (const url of ["https://goat.example/goat://a", "goatx://a", "javascript:goat://", "x-goat://a", "goat", "", 42, undefined, "goat://" + "a".repeat(9000)]) {
      assert.equal(isGoatDeepLinkSchemeUrl(url), false, String(url).slice(0, 40));
    }
  });
});

describe("createFullscreenExitController", () => {
  it("leaves tracked guest HTML fullscreen and the page's HTML fullscreen, never the window's OS fullscreen", () => {
    const controller = createFullscreenExitController();
    const win = new FakeWindow();
    const playing = new FakeContents();
    const idle = new FakeContents();
    controller.trackGuestWebContents(playing, win);
    controller.trackGuestWebContents(playing, win);
    controller.trackGuestWebContents(idle, win);
    assert.equal(playing.listeners.get("will-navigate")?.length, 1, "a guest is tracked once");
    playing.emit("enter-html-full-screen");

    controller.exitAllFullscreen(win);
    assert.equal(playing.scripts.length, 1);
    assert.match(playing.scripts[0]!, /document\.exitFullscreen\(\)/u);
    assert.equal(idle.scripts.length, 0, "a guest that is not in fullscreen is left alone");
    assert.equal(win.webContents.scripts.length, 1);
    assert.deepEqual(win.osFullscreenCalls, [], "a deep link never takes the person's window out of OS fullscreen");
    assert.equal(win.fullScreen, true);
    assert.equal(win.simpleFullScreen, true);

    // A guest that left fullscreen, or was destroyed, is no longer touched.
    playing.emit("leave-html-full-screen");
    idle.emit("enter-html-full-screen");
    idle.destroyed = true;
    idle.emit("destroyed");
    controller.exitAllFullscreen(undefined);
    assert.equal(playing.scripts.length, 1);
    assert.equal(idle.scripts.length, 0);
  });

  it("leaves HTML fullscreen when a guest navigates to a GOAT link, in either listener shape", () => {
    const controller = createFullscreenExitController();
    const win = new FakeWindow();
    const guest = new FakeContents();
    controller.trackGuestWebContents(guest, win);

    guest.emit("will-navigate", { preventDefault() {} }, "https://example.com/");
    assert.equal(guest.scripts.length, 0);
    assert.equal(win.webContents.scripts.length, 0);

    guest.emit("will-navigate", { preventDefault() {} }, "goat://threads/t-1");
    assert.equal(guest.scripts.length, 1);
    assert.equal(win.webContents.scripts.length, 1);

    guest.emit("will-navigate", { url: "goat2://settings" });
    assert.equal(guest.scripts.length, 2);
    assert.equal(win.webContents.scripts.length, 2);
    assert.deepEqual(win.osFullscreenCalls, []);
  });

  it("never throws on destroyed or script-less contents and windows", () => {
    const controller = createFullscreenExitController();
    const win = new FakeWindow();
    win.destroyed = true;
    controller.exitAllFullscreen(win);
    assert.equal(win.webContents.scripts.length, 0, "a destroyed window is not touched");

    const throwing = new FakeContents();
    throwing.executeJavaScript = () => {
      throw new Error("Script failed to execute");
    };
    const live = new FakeWindow();
    controller.trackGuestWebContents(throwing, live);
    throwing.emit("enter-html-full-screen");
    assert.doesNotThrow(() => controller.exitAllFullscreen(live));
    const plain: FullscreenWindowLike = { isDestroyed: () => false };
    assert.doesNotThrow(() => controller.exitAllFullscreen(plain));
  });
});
