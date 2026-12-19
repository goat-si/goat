import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  createMainWindowNavigationGuard,
  createSubframeNavigationGuard,
  isSameOriginRendererNavigation,
  isUntrustedSandboxShellPathname,
} from "./rendererNavigation.ts";

describe("isSameOriginRendererNavigation", () => {
  it("allows trusted same-origin app routes", () => {
    assert.equal(
      isSameOriginRendererNavigation({
        applicationUrl: "goat2://app/",
        navigationUrl: "goat2://app/threads/thr_123",
      }),
      true,
    );
    assert.equal(
      isSameOriginRendererNavigation({
        applicationUrl: "http://localhost:5733/",
        navigationUrl: "http://localhost:5733/settings/general?tab=1",
      }),
      true,
    );
  });

  it("blocks /live-visual-shell.html (and encoded/case variants) from privileged top-level navigation", () => {
    for (const navigationUrl of [
      "goat2://app/live-visual-shell.html",
      "goat2://app/live-visual-shell.html?compact=1#goat-theme=%7B%7D",
      "goat2://app/LIVE-VISUAL-SHELL.HTML",
      "goat2://app//live-visual-shell.html",
      "goat2://app/%6cive-visual-shell.html",
      "goat2://app/live-visual-shell.html/",
      "http://localhost:5733/live-visual-shell.html",
    ]) {
      assert.equal(
        isSameOriginRendererNavigation({
          applicationUrl: navigationUrl.startsWith("http:")
            ? "http://localhost:5733/"
            : "goat2://app/",
          navigationUrl,
        }),
        false,
        `must exclude ${navigationUrl} from trusted top-level app URLs`,
      );
    }

    assert.equal(isUntrustedSandboxShellPathname("/live-visual-shell.html"), true);
    assert.equal(isUntrustedSandboxShellPathname("/index.html"), false);
  });

  it("rejects cross-origin and different-scheme navigations", () => {
    assert.equal(
      isSameOriginRendererNavigation({
        applicationUrl: "goat2://app/",
        navigationUrl: "goat2-dev://app/",
      }),
      false,
    );
    assert.equal(
      isSameOriginRendererNavigation({
        applicationUrl: "goat2://app/",
        navigationUrl: "https://example.com/",
      }),
      false,
    );
  });
});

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

  it("blocks non-app subframes on 1-arg will-frame-navigate without interfering with main-frame loads", () => {
    const logs: string[] = [];
    const subframeGuard = createSubframeNavigationGuard({
      isAppUrl: (url) => isSameOriginRendererNavigation({ applicationUrl: "goat2://app/", navigationUrl: url }),
      log: (msg) => logs.push(msg),
    });

    let mainPrevented = false;
    subframeGuard({ preventDefault: () => { mainPrevented = true; }, isMainFrame: true, url: "https://example.com/" });
    assert.equal(mainPrevented, false, "main-frame events must be deferred to will-navigate");

    let subAppPrevented = false;
    subframeGuard({ preventDefault: () => { subAppPrevented = true; }, isMainFrame: false, url: "goat2://app/settings" });
    assert.equal(subAppPrevented, false);

    let subEvilPrevented = false;
    subframeGuard({ preventDefault: () => { subEvilPrevented = true; }, isMainFrame: false, url: "https://evil.example/" });
    assert.equal(subEvilPrevented, true);
    assert.equal(logs.length, 1);
  });
});
