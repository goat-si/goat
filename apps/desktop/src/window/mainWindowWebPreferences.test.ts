import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { mainWindowWebPreferences } from "./mainWindowWebPreferences.ts";

describe("main window webPreferences", () => {
  it("keeps the sandboxed, isolated renderer and caches compiled script from the first load", () => {
    assert.deepEqual(mainWindowWebPreferences("/app/dist/preload.cjs"), {
      preload: "/app/dist/preload.cjs",
      backgroundThrottling: true,
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      webviewTag: true,
      disableHtmlFullscreenWindowResize: true,
      v8CacheOptions: "bypassHeatCheck",
      spellcheck: false,
    });
  });
});
