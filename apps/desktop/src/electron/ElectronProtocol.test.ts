import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  DOC_VIEWER_HEADER_CSP,
  DOC_VIEWER_PERMISSIONS_POLICY,
} from "@goat2/client/doc-viewer-sandbox";
import { isSameOriginRendererNavigation } from "../window/rendererNavigation.ts";
import {
  LIVE_VISUAL_SHELL_PATH,
  contentSecurityPolicyForDesktopPath,
  desktopSchemePrivileges,
  makeDesktopContentSecurityPolicy,
  securityHeadersForDesktopPath,
  makeLiveVisualShellContentSecurityPolicy,
  serveDesktopAsset,
} from "./ElectronProtocol.ts";

describe("makeDesktopContentSecurityPolicy", () => {
  it("forbids plugins/objects and restricts base-uri and form-action", () => {
    const policy = makeDesktopContentSecurityPolicy("goat2");
    const directives = new Map(
      policy.split(";").map((part) => {
        const trimmed = part.trim();
        const space = trimmed.indexOf(" ");
        return space === -1
          ? [trimmed, ""]
          : [trimmed.slice(0, space), trimmed.slice(space + 1)];
      }),
    );

    assert.equal(directives.get("default-src"), "'self'");
    assert.equal(directives.get("object-src"), "'none'");
    // Top-level shell: nothing may embed it (GOAT Artifacts P1-C).
    assert.equal(directives.get("frame-ancestors"), "'none'");
    assert.equal(directives.get("base-uri"), "'self'");
    assert.equal(directives.get("form-action"), "'self'");
    assert.doesNotMatch(directives.get("object-src") ?? "", /https?:/i);
    assert.doesNotMatch(directives.get("script-src") ?? "", /'unsafe-inline'/i);
    assert.doesNotMatch(directives.get("script-src") ?? "", /'unsafe-eval'/i);
  });

  it("serves /live-visual-shell.html with isolated zero-egress sandbox CSP while keeping parent routes strict", () => {
    const shellPolicy = contentSecurityPolicyForDesktopPath("goat2", LIVE_VISUAL_SHELL_PATH);
    assert.equal(shellPolicy, makeLiveVisualShellContentSecurityPolicy());
    assert.match(shellPolicy, /default-src 'none'/);
    assert.match(shellPolicy, /script-src 'unsafe-inline'/);
    assert.match(shellPolicy, /style-src 'unsafe-inline'/);
    assert.match(shellPolicy, /frame-src 'none'/);
    assert.match(shellPolicy, /frame-ancestors 'self'/);
    assert.match(shellPolicy, /sandbox allow-scripts allow-forms/);
    assert.doesNotMatch(shellPolicy, /allow-same-origin/);
    assert.doesNotMatch(shellPolicy, /https?:/i);

    for (const variant of [
      "/LIVE-VISUAL-SHELL.HTML",
      "//live-visual-shell.html",
      "/%6cive-visual-shell.html",
      "/live-visual-shell.html/",
      "/live-visual-shell.html/extra",
      "/.%2flive-visual-shell.html",
      "/a%2f..%2flive-visual-shell.html",
      "/%5clive-visual-shell.html",
      "/artifact-shell.html",
      "/ARTIFACT-SHELL.HTML",
      "/%61rtifact-shell.html",
      "/%2e%2fartifact-shell.html",
      "/artifact-shell.html/",
    ]) {
      assert.equal(
        contentSecurityPolicyForDesktopPath("goat2", variant),
        shellPolicy,
        `expected isolated sandbox CSP for ${variant}`,
      );
    }

    assert.deepEqual(securityHeadersForDesktopPath("goat2", "/live-visual-shell.html"), {
      "Content-Security-Policy": shellPolicy,
      "Permissions-Policy": DOC_VIEWER_PERMISSIONS_POLICY,
      "Referrer-Policy": "no-referrer",
    });
    assert.deepEqual(securityHeadersForDesktopPath("goat2", "/artifact-shell.html"), {
      "Content-Security-Policy": shellPolicy,
      "Permissions-Policy": DOC_VIEWER_PERMISSIONS_POLICY,
      "Referrer-Policy": "no-referrer",
    });
    const appPolicy = contentSecurityPolicyForDesktopPath("goat2", "/index.html");
    assert.equal(appPolicy, makeDesktopContentSecurityPolicy("goat2"));
    assert.doesNotMatch(appPolicy, /script-src[^;]*'unsafe-inline'/);
    // Offline shells name WebRTC as blocked. The app's own policy must not: Live Voice runs there.
    assert.match(shellPolicy, /; webrtc 'block'(?:;|$)/u);
    assert.match(DOC_VIEWER_HEADER_CSP, /; webrtc 'block'(?:;|$)/u);
    assert.doesNotMatch(appPolicy, /webrtc/u);
  });

  it("serves /doc-viewer-shell.html with the document viewer's own zero-exfil policy, never the live visual one", () => {
    for (const variant of ["/doc-viewer-shell.html", "/DOC-VIEWER-SHELL.HTML", "/%64oc-viewer-shell.html", "/doc-viewer-shell.html/"]) {
      assert.equal(contentSecurityPolicyForDesktopPath("goat2", variant), DOC_VIEWER_HEADER_CSP, variant);
    }
    assert.match(DOC_VIEWER_HEADER_CSP, /script-src 'sha256-[A-Za-z0-9+/]+='/u);
    assert.doesNotMatch(DOC_VIEWER_HEADER_CSP, /script-src[^;]*'unsafe-inline'|allow-forms|allow-same-origin/u);
    assert.deepEqual(securityHeadersForDesktopPath("goat2", "/doc-viewer-shell.html"), {
      "Content-Security-Policy": DOC_VIEWER_HEADER_CSP,
      "Permissions-Policy": DOC_VIEWER_PERMISSIONS_POLICY,
      "Referrer-Policy": "no-referrer",
    });
    assert.deepEqual(Object.keys(securityHeadersForDesktopPath("goat2", "/index.html")), ["Content-Security-Policy"]);
    // The main window, which holds the preload bridge, never navigates onto the shell.
    assert.equal(
      isSameOriginRendererNavigation({ applicationUrl: "goat2://app/", navigationUrl: "goat2://app/doc-viewer-shell.html" }),
      false,
    );
  });
});

// #5665: the packaged renderer is built with --base=./, so a page at a nested route (goat2-nightly://app/threads/<id>,
// /popout/thread/<id>) asks for ./assets/... under that route. Before the fix those answered 404 and the window stayed white.
describe("serveDesktopAsset under nested routes", () => {
  const withWebRoot = async (run: (root: string) => Promise<void>) => {
    const root = mkdtempSync(join(tmpdir(), "goat2-desktop-asset-"));
    try {
      mkdirSync(join(root, "assets"));
      writeFileSync(join(root, "index.html"), '<script type="module" src="./assets/app.js"></script>');
      writeFileSync(join(root, "assets", "app.js"), "export const app = 1;");
      writeFileSync(join(root, "theme-boot.js"), "void 0;");
      writeFileSync(join(root, "live-visual-shell.html"), "shell");
      await run(root);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  };
  const get = async (root: string, url: string, accept = "*/*") => {
    const response = await serveDesktopAsset(new Request(url, { headers: { accept } }), root);
    return { status: response.status, type: response.headers.get("content-type"), body: await response.text() };
  };

  it("serves the app page and its relative module from a nested thread route", async () => {
    await withWebRoot(async (root) => {
      const page = await get(root, "goat2-nightly://app/threads/thr_3eb45aee", "text/html,application/xhtml+xml");
      assert.equal(page.status, 200);
      assert.match(page.body, /\.\/assets\/app\.js/);
      const script = await get(root, "goat2-nightly://app/threads/assets/app.js");
      assert.deepEqual(script, { status: 200, type: "text/javascript; charset=utf-8", body: "export const app = 1;" });
      const popoutScript = await get(root, "goat2-nightly://app/popout/thread/thr_1/assets/app.js");
      assert.equal(popoutScript.body, "export const app = 1;");
      const rootFile = await get(root, "goat2-nightly://app/popout/thread/theme-boot.js");
      assert.deepEqual([rootFile.status, rootFile.body], [200, "void 0;"]);
    });
  });

  it("never aliases HTML, a missing file or a path outside the web root", async () => {
    await withWebRoot(async (root) => {
      assert.equal((await get(root, "goat2://app/threads/live-visual-shell.html")).status, 404);
      assert.equal((await get(root, "goat2://app/threads/assets/missing.js")).status, 404);
      // Encoded slashes survive URL parsing and decode to a path that leaves the root: refused before any alias.
      assert.equal((await get(root, "goat2://app/threads/..%2f..%2f..%2f..%2fetc%2fhosts.js")).status, 404);
      assert.equal((await get(root, "goat2://app/%5clive-visual-shell.html")).status, 400);
      assert.equal((await get(root, "goat2://app/assets/app.js")).body, "export const app = 1;");
      assert.equal((await get(root, "goat2://other/threads/assets/app.js")).status, 404);
      // Only the nested routes the renderer has reach the root's files; any other missing file stays missing.
      assert.equal((await get(root, "goat2://app/assets/theme-boot.js")).status, 404);
      assert.equal((await get(root, "goat2://app/settings/providers/assets/app.js")).status, 404);
    });
  });
});

describe("desktopSchemePrivileges", () => {
  it("enables V8 codeCache on both production and nightly schemes while leaving dev off", () => {
    const schemes = desktopSchemePrivileges();
    const byScheme = new Map(schemes.map((entry) => [entry.scheme, entry.privileges]));
    assert.equal(byScheme.get("goat2")?.codeCache, true);
    assert.equal(byScheme.get("goat2-nightly")?.codeCache, true);
    assert.notEqual(byScheme.get("goat2-dev")?.codeCache, true);
  });
});
