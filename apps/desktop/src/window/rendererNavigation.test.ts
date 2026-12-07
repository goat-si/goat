import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createMainWindowNavigationGuard } from "./rendererNavigation.ts";

function harness() {
  const opened: string[] = [];
  const logs: string[] = [];
  const guard = createMainWindowNavigationGuard({
    isAppUrl: (url) => url.startsWith("goat2://app/"),
    openExternal: (url) => opened.push(url),
    log: (message) => logs.push(message),
  });
  const run = (kind: "navigate" | "redirect", url: string) => {
    let prevented = false;
    guard(kind)({ preventDefault: () => (prevented = true) }, url);
    return prevented;
  };
  return { opened, logs, run };
}

describe("main window navigation guard (OS-LAUNCH)", () => {
  it("lets the app's own pages load", () => {
    const h = harness();
    assert.equal(h.run("navigate", "goat2://app/thread/a"), false);
    assert.equal(h.run("redirect", "goat2://app/settings"), false);
    assert.deepEqual(h.opened, []);
  });

  it("opens a followed link in the default browser instead of the app window", () => {
    const h = harness();
    assert.equal(h.run("navigate", "https://example.com/docs"), true);
    assert.deepEqual(h.opened, ["https://example.com/docs"]);
  });

  it("stops a redirect away from the app without opening a browser", () => {
    const h = harness();
    assert.equal(h.run("redirect", "https://example.com/elsewhere"), true);
    assert.deepEqual(h.opened, []);
    assert.equal(h.logs.length, 1);
  });
});
