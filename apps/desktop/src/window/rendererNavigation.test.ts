import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  isSameOriginRendererNavigation,
  isUntrustedSandboxShellPathname,
} from "./rendererNavigation.ts";
import {
  createMainWindowNavigationGuard,
  createSubframeNavigationGuard,
  isAllowedDesktopSubframeUrl,
  isAllowedSubframeNavigation,
  isTrustedMainFrameWindowOpen,
  loopbackHttpOriginFromWsUrl,
} from "./subframeNavigationPolicy.ts";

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
      "goat2://app/.%2flive-visual-shell.html",
      "goat2://app/a%2f..%2flive-visual-shell.html",
      "goat2://app/%5clive-visual-shell.html",
      "goat2://app/%2e%2fartifact-shell.html",
      "goat2://app/%2e%2fdoc-viewer-shell.html",
      "goat2://app/artifact-shell.html",
      "http://localhost:5733/live-visual-shell.html",
      "http://localhost:5733/.%2flive-visual-shell.html",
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

  it("permits exact same-origin sandbox shells and active local host render routes in subframes while blocking variants and external origins (#6835)", () => {
    const hostHttpOrigin = loopbackHttpOriginFromWsUrl("ws://127.0.0.1:3873/ws");
    assert.equal(hostHttpOrigin, "http://127.0.0.1:3873");
    assert.equal(loopbackHttpOriginFromWsUrl("wss://localhost:3873/ws"), "https://localhost:3873");
    assert.equal(loopbackHttpOriginFromWsUrl("ws://[::1]:3873/ws"), "http://[::1]:3873");
    assert.equal(loopbackHttpOriginFromWsUrl("ws://evil.example:3873/ws"), null);
    assert.equal(loopbackHttpOriginFromWsUrl("ws://user:pass@127.0.0.1:3873/ws"), null);
    assert.equal(loopbackHttpOriginFromWsUrl("javascript:alert(1)"), null);
    assert.equal(loopbackHttpOriginFromWsUrl(null), null);

    // Packaged custom schemes (goat2, goat2-nightly, goat2-dev) and dev server origin.
    for (const applicationUrl of [
      "goat2://app/",
      "goat2-nightly://app/",
      "goat2-dev://app/?safeAppearance=1",
      "http://localhost:5733/",
    ]) {
      const origin = new URL(applicationUrl).protocol + "//" + new URL(applicationUrl).host;
      for (const allowedUrl of [
        `${origin}/live-visual-shell.html`,
        `${origin}/live-visual-shell.html?compact=1#goat-theme=%7B%7D`,
        `${origin}/live-visual-shell.html#goat-theme=%7B%22appearance%22%3A%22dark%22%7D`,
        `${origin}/doc-viewer-shell.html#0123456789abcdef0123456789abcdef`,
        `${origin}/artifact-shell.html`,
        "http://127.0.0.1:3873/api/assets/tok-123/report.html#goat-theme=%7B%7D",
        "http://127.0.0.1:3873/api/assets/tok-123",
        "http://127.0.0.1:3873/api/artifacts/render/tok-abc/index.html",
        "about:srcdoc",
      ]) {
        assert.equal(
          isAllowedSubframeNavigation({ applicationUrl, navigationUrl: allowedUrl, hostHttpOrigin }),
          true,
          `expected subframe allow for ${allowedUrl} under ${applicationUrl}`,
        );
        // Main-frame invariant: none of these sandbox/host URLs are ever trusted top-level app URLs.
        assert.equal(
          isSameOriginRendererNavigation({ applicationUrl, navigationUrl: allowedUrl }),
          false,
          `top-level navigation must keep blocking ${allowedUrl}`,
        );
      }

      // Non-canonical variants, credentials, traversal, wrong host/port/scheme, and arbitrary routes remain blocked.
      for (const blockedUrl of [
        `${origin}/LIVE-VISUAL-SHELL.HTML`,
        `${origin}/%6cive-visual-shell.html`,
        `${origin}//live-visual-shell.html`,
        `${origin}/live-visual-shell.html/`,
        `${origin}/live-visual-shell.html/extra`,
        `${origin}/foo/../live-visual-shell.html`,
        `${origin}/.%2flive-visual-shell.html`,
        `${origin}/a%2f..%2flive-visual-shell.html`,
        `${origin}/%5clive-visual-shell.html`,
        ` ${origin}/live-visual-shell.html`,
        `${origin}/DOC-VIEWER-SHELL.HTML`,
        `${origin}/%64oc-viewer-shell.html`,
        `${origin}/%2e%2fdoc-viewer-shell.html`,
        `${origin}/doc-viewer-shell.html/`,
        `${origin}/ARTIFACT-SHELL.HTML`,
        `${origin}/%61rtifact-shell.html`,
        `${origin}/%2e%2fartifact-shell.html`,
        `${origin}/artifact-shell.html/`,
        `${origin}/artifact-shell.html/extra`,
        `${new URL(applicationUrl).protocol}//user:pass@${new URL(applicationUrl).host}/live-visual-shell.html`,
        "https://evil.example/live-visual-shell.html",
        "https://evil.example/doc-viewer-shell.html",
        "https://evil.example/artifact-shell.html",
        "https://evil.example/api/assets/tok-123",
        "https://evil.example/api/artifacts/render/tok-abc/index.html",
        "goat2-other://app/live-visual-shell.html",
        "http://127.0.0.1:9999/api/assets/tok-123",
        "http://127.0.0.1:9999/api/artifacts/render/tok-abc/index.html",
        "http://127.0.0.1:3873/",
        "http://127.0.0.1:3873/health",
        "http://127.0.0.1:3873/ws",
        "http://127.0.0.1:3873/api/assets/",
        "http://127.0.0.1:3873/api/assets/../health",
        "http://127.0.0.1:3873/api/assets/%2e%2e/health",
        "http://127.0.0.1:3873/api/assets/tok/..%2f..%2fhealth",
        "http://127.0.0.1:3873/api/assets/tok//file.html",
        "http://127.0.0.1:3873/api/artifacts/render/",
        "http://127.0.0.1:3873/api/artifacts/render/../storage/get",
        "http://user:pass@127.0.0.1:3873/api/assets/tok-123",
        "about:srcdoc?x=1",
        "about:srcdoc#x",
        "about:blank",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:text/html,<script>alert(1)</script>",
      ]) {
        assert.equal(
          isAllowedSubframeNavigation({ applicationUrl, navigationUrl: blockedUrl, hostHttpOrigin }),
          false,
          `expected subframe block for ${blockedUrl} under ${applicationUrl}`,
        );
      }
    }

    // Fail closed on local host routes when hostHttpOrigin is absent; convenience helper matches.
    assert.equal(
      isAllowedSubframeNavigation({
        applicationUrl: "goat2://app/",
        navigationUrl: "http://127.0.0.1:3873/api/assets/tok-123",
        hostHttpOrigin: null,
      }),
      false,
    );
    assert.equal(isAllowedDesktopSubframeUrl("goat2://app/", "goat2://app/live-visual-shell.html", null), true);
    assert.equal(isAllowedDesktopSubframeUrl("goat2://app/", "http://127.0.0.1:3873/api/artifacts/render/tok/index.html", null), false);
    assert.equal(
      isAllowedDesktopSubframeUrl("goat2://app/", "http://127.0.0.1:3873/api/artifacts/render/tok/index.html", "ws://127.0.0.1:3873/ws"),
      true,
    );
    assert.equal(isAllowedDesktopSubframeUrl("goat2://app/", undefined, "ws://127.0.0.1:3873/ws"), false);

    // Guard permits trusted subframe targets and blocks untrusted ones with logging.
    const logs: string[] = [];
    const subframeGuard = createSubframeNavigationGuard({
      isAppUrl: (url) => isSameOriginRendererNavigation({ applicationUrl: "goat2://app/", navigationUrl: url }),
      isAllowedSubframeUrl: (url) =>
        isAllowedSubframeNavigation({ applicationUrl: "goat2://app/", navigationUrl: url, hostHttpOrigin }),
      log: (msg) => logs.push(msg),
    });

    for (const allowedUrl of [
      "goat2://app/live-visual-shell.html#goat-theme=%7B%7D",
      "goat2://app/live-visual-shell.html?compact=1#goat-theme=%7B%7D",
      "goat2://app/doc-viewer-shell.html#0123456789abcdef0123456789abcdef",
      "http://127.0.0.1:3873/api/assets/tok-123#goat-theme=%7B%7D",
      "http://127.0.0.1:3873/api/artifacts/render/tok-123/index.html",
    ]) {
      let prevented = false;
      subframeGuard({ preventDefault: () => { prevented = true; }, isMainFrame: false, url: allowedUrl });
      assert.equal(prevented, false, `subframe guard must allow ${allowedUrl}`);
    }
    assert.equal(logs.length, 0);

    let blockedVariant = false;
    subframeGuard({
      preventDefault: () => { blockedVariant = true; },
      isMainFrame: false,
      url: "goat2://app/LIVE-VISUAL-SHELL.HTML",
    });
    assert.equal(blockedVariant, true);

    let blockedExtraPath = false;
    subframeGuard({
      preventDefault: () => { blockedExtraPath = true; },
      isMainFrame: false,
      url: "goat2://app/live-visual-shell.html/extra",
    });
    assert.equal(blockedExtraPath, true);

    let blockedExternal = false;
    subframeGuard({
      preventDefault: () => { blockedExternal = true; },
      isMainFrame: false,
      url: "https://evil.example/live-visual-shell.html",
    });
    assert.equal(blockedExternal, true);
    assert.equal(logs.length, 3);
  });
});

describe("isTrustedMainFrameWindowOpen (#6817)", () => {
  const isAppUrl = (url: string | undefined) =>
    url !== undefined && isSameOriginRendererNavigation({ applicationUrl: "goat2://app/", navigationUrl: url });

  it("allows plain click (foreground-tab/new-window/default) and Cmd/Ctrl+click (background-tab) from the trusted main frame", () => {
    const mainFrame = { url: "goat2://app/bot/main", parent: null, frameTreeNodeId: 1, processId: 10, routingId: 20 };
    const contents = { mainFrame, getURL: () => "goat2://app/bot/main" };

    for (const disposition of ["foreground-tab", "background-tab", "new-window", "default"] as const) {
      assert.equal(
        isTrustedMainFrameWindowOpen(contents, { disposition, frame: mainFrame }, isAppUrl),
        true,
        `expected disposition=${disposition} from mainFrame to be allowed`,
      );
    }
  });

  it("allows a distinct WebFrameMain wrapper matching the live top-level main frame identity", () => {
    const mainFrame = { url: "goat2://app/", parent: null, frameTreeNodeId: 7, processId: 42, routingId: 3 };
    const contents = { mainFrame, getURL: () => "goat2://app/" };

    assert.equal(
      isTrustedMainFrameWindowOpen(
        contents,
        {
          disposition: "foreground-tab",
          frame: { url: "goat2://app/", parent: null, frameTreeNodeId: 7, processId: 42, routingId: 3 },
        },
        isAppUrl,
      ),
      true,
    );
    assert.equal(
      isTrustedMainFrameWindowOpen(
        contents,
        {
          disposition: "background-tab",
          frame: { url: "goat2://app/", parent: null, processId: 42, routingId: 3 },
        },
        isAppUrl,
      ),
      true,
    );
  });

  it("denies subframes, null/detached frames, mismatched frameTreeNodeId, non-app URLs, other disposition, and non-gesture opens", () => {
    const mainFrame = { url: "goat2://app/", parent: null, frameTreeNodeId: 7, processId: 42, routingId: 3 };
    const contents = { mainFrame, getURL: () => "goat2://app/" };

    assert.equal(isTrustedMainFrameWindowOpen(contents, { disposition: "foreground-tab", frame: null }, isAppUrl), false);
    assert.equal(
      isTrustedMainFrameWindowOpen(
        contents,
        { disposition: "foreground-tab", frame: { url: "goat2://app/live-visual-shell.html", parent: mainFrame, frameTreeNodeId: 8 } },
        isAppUrl,
      ),
      false,
    );
    assert.equal(
      isTrustedMainFrameWindowOpen(
        contents,
        { disposition: "foreground-tab", frame: { url: "goat2://app/", parent: mainFrame, frameTreeNodeId: 7, processId: 42, routingId: 3 } },
        isAppUrl,
      ),
      false,
    );
    assert.equal(
      isTrustedMainFrameWindowOpen(
        contents,
        { disposition: "foreground-tab", frame: { url: "goat2://app/", parent: null, frameTreeNodeId: 99, processId: 42, routingId: 3 } },
        isAppUrl,
      ),
      false,
    );
    assert.equal(
      isTrustedMainFrameWindowOpen(
        contents,
        { disposition: "foreground-tab", frame: { url: "goat2://app/", parent: null, frameTreeNodeId: 7, detached: true } },
        isAppUrl,
      ),
      false,
    );
    assert.equal(
      isTrustedMainFrameWindowOpen(
        contents,
        { disposition: "foreground-tab", frame: { url: "goat2://app/", parent: null, frameTreeNodeId: 7, isDestroyed: () => true } },
        isAppUrl,
      ),
      false,
    );
    assert.equal(
      isTrustedMainFrameWindowOpen(contents, { disposition: "foreground-tab", frame: mainFrame, userGesture: false }, isAppUrl),
      false,
    );
    assert.equal(
      isTrustedMainFrameWindowOpen(contents, { disposition: "other", frame: mainFrame }, isAppUrl),
      false,
    );
    assert.equal(
      isTrustedMainFrameWindowOpen({ mainFrame, getURL: () => "https://evil.example/" }, { disposition: "foreground-tab" }, isAppUrl),
      false,
    );
    assert.equal(
      isTrustedMainFrameWindowOpen(
        { getURL: () => "goat2://app/" },
        { disposition: "foreground-tab", frame: { url: "goat2://app/", parent: null } },
        isAppUrl,
      ),
      false,
    );
  });
});
