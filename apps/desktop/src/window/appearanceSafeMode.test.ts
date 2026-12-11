// Appearance recovery on Desktop: --safe-mode and the crashed-page fallback load the app with ?safeAppearance=1, and a
// live page gets the reset-appearance menu action.
import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { isSafeModeLaunch, resetAppearanceFromMenu, withSafeAppearance } from "./appearanceSafeMode.ts";

function contents(crashed: boolean, url = "goat2://app/index.html#/threads") {
  const sent: Array<[string, string]> = [];
  const loaded: string[] = [];
  return {
    sent,
    loaded,
    isDestroyed: () => false,
    isCrashed: () => crashed,
    getURL: () => url,
    send: (channel: string, action: string) => void sent.push([channel, action]),
    loadURL: (next: string) => {
      loaded.push(next);
      return Promise.resolve();
    },
  };
}

describe("appearance safe mode on Desktop", () => {
  it("reads --safe-mode and adds the query flag", () => {
    assert.equal(isSafeModeLaunch(["electron", ".", "--safe-mode"]), true);
    assert.equal(isSafeModeLaunch(["electron", "."]), false);
    assert.equal(withSafeAppearance("goat2://app/index.html"), "goat2://app/index.html?safeAppearance=1");
    assert.equal(withSafeAppearance("http://127.0.0.1:5173/?x=1#/s"), "http://127.0.0.1:5173/?x=1&safeAppearance=1#/s");
    assert.equal(withSafeAppearance("not a url"), "not a url");
  });

  it("sends the reset to a live page and reloads a crashed one in safe mode", () => {
    const live = contents(false);
    assert.equal(resetAppearanceFromMenu(live, "desktop:menu-action", "goat2://app/index.html"), "sent");
    assert.deepEqual(live.sent, [["desktop:menu-action", "reset-appearance"]]);
    assert.deepEqual(live.loaded, []);

    const crashed = contents(true);
    assert.equal(resetAppearanceFromMenu(crashed, "desktop:menu-action", "goat2://app/index.html"), "safe-reload");
    assert.deepEqual(crashed.sent, []);
    assert.deepEqual(crashed.loaded, ["goat2://app/index.html?safeAppearance=1#/threads"]);

    const blank = contents(true, "");
    resetAppearanceFromMenu(blank, "desktop:menu-action", "goat2://app/index.html");
    assert.deepEqual(blank.loaded, ["goat2://app/index.html?safeAppearance=1"]);
    assert.equal(resetAppearanceFromMenu(undefined, "desktop:menu-action", "x"), "no-window");
  });
});
