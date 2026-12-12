import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  buildOAuthCallbackAppUrl,
  classifyIncomingDeepLink,
  parseOAuthCallbackDeepLink,
  parseThreadLinkUrl,
  registerDefaultProtocolClients,
  resolveProtocolRegistrationSchemes,
  validateOpenFilePath,
} from "./deepLinks.ts";

describe("deepLinks", () => {
  it("parses valid goat-thread://v1/<threadId> links and rejects malformed or encoded-traversal ones", () => {
    assert.equal(parseThreadLinkUrl("goat-thread://v1/thr_01abc"), "thr_01abc");
    assert.equal(parseThreadLinkUrl("GOAT-THREAD://V1/thr%20encoded"), "thr%20encoded");

    assert.equal(parseThreadLinkUrl("goat-thread://v1/"), null);
    assert.equal(parseThreadLinkUrl("goat-thread://v2/thr_1"), null);
    assert.equal(parseThreadLinkUrl("goat-thread://v1/.."), null);
    assert.equal(parseThreadLinkUrl("goat-thread://v1/a/b"), null);
    assert.equal(parseThreadLinkUrl("goat-thread://v1/thr_1?foo=bar"), null);
    assert.equal(parseThreadLinkUrl("goat-thread://v1/thr_1#sec"), null);
    assert.equal(parseThreadLinkUrl("goat-thread://v1/thr 1"), null);
    assert.equal(parseThreadLinkUrl("goat-thread://v1/thr\0bad"), null);
    assert.equal(parseThreadLinkUrl("goat-thread://v1/%2e%2e"), null);
    assert.equal(parseThreadLinkUrl("goat-thread://v1/a%2fb"), null);
    assert.equal(parseThreadLinkUrl("goat-thread://v1/a%5cb"), null);
    assert.equal(parseThreadLinkUrl("goat-thread://v1/thr%00bad"), null);
    assert.equal(parseThreadLinkUrl("goat-thread://v1/thr%0abad"), null);
    assert.equal(parseThreadLinkUrl("goat-thread://v1/thr%ZZbad"), null);
    assert.equal(parseThreadLinkUrl("https://example.com/v1/thr_1"), null);
  });

  it("classifies thread links and same-origin app URLs while ignoring untrusted origins", () => {
    const appUrl = "goat2-dev://app/";
    assert.deepEqual(classifyIncomingDeepLink("goat-thread://v1/thr_42", appUrl), {
      kind: "thread",
      threadId: "thr_42",
      url: "goat-thread://v1/thr_42",
    });
    // #5621: an app link to Settings opens Settings in the running page; other app pages load as before.
    assert.deepEqual(classifyIncomingDeepLink("goat2-dev://app/settings/providers", appUrl), {
      kind: "settings",
      path: "/settings/providers",
      url: "goat2-dev://app/settings/providers",
    });
    assert.deepEqual(classifyIncomingDeepLink("goat2-dev://app/inbox", appUrl), {
      kind: "app",
      url: "goat2-dev://app/inbox",
    });
    assert.equal(classifyIncomingDeepLink("goat://app/settings", appUrl), null);
    assert.equal(classifyIncomingDeepLink("https://evil.example/goat-thread", appUrl), null);
    assert.equal(classifyIncomingDeepLink(undefined, appUrl), null);
  });

  // #5621: goat2-nightly://settings launched the app and opened nothing.
  it("classifies the app's own settings links, and app links to Settings, as Settings at the page they name", () => {
    const appUrl = "goat2-nightly://app/";
    const settings = (url: string) => classifyIncomingDeepLink(url, appUrl);
    assert.deepEqual(settings("goat2-nightly://settings"), { kind: "settings", path: "/settings", url: "goat2-nightly://settings" });
    assert.deepEqual(settings("goat2-nightly://settings/"), { kind: "settings", path: "/settings", url: "goat2-nightly://settings/" });
    assert.deepEqual(settings("goat2-nightly://settings/computer-use"), {
      kind: "settings",
      path: "/settings/computer-use",
      url: "goat2-nightly://settings/computer-use",
    });
    assert.deepEqual(settings("GOAT2-NIGHTLY://Settings/Providers/"), {
      kind: "settings",
      path: "/settings/providers",
      url: "GOAT2-NIGHTLY://Settings/Providers/",
    });
    assert.deepEqual(settings("goat2-nightly://app/settings"), { kind: "settings", path: "/settings", url: "goat2-nightly://app/settings" });
    // Another channel's scheme is never this app's: Nightly does not take Stable's or Dev's links.
    assert.equal(settings("goat2://settings"), null);
    assert.equal(settings("goat2-dev://settings/providers"), null);
    // Only plain page names, at most three deep, and nothing else in the link.
    for (const refused of [
      "goat2-nightly://settings/pro viders",
      "goat2-nightly://settings/%2e%2e/x",
      "goat2-nightly://settings/a/b/c/d",
      "goat2-nightly://settings/-x",
      "goat2-nightly://settings/" + "x".repeat(65),
      "goat2-nightly://settings?tab=x",
      "goat2-nightly://settings#x",
      "goat2-nightly://user@settings",
      "goat2-nightly://settings:9/x",
    ]) {
      assert.equal(settings(refused), null, refused);
    }
    // An app link with a query or fragment (OAuth's resume page) still loads as a page, untouched.
    assert.deepEqual(settings("goat2-nightly://app/settings/channels#state=s&channel_oauth=h"), {
      kind: "app",
      url: "goat2-nightly://app/settings/channels#state=s&channel_oauth=h",
    });
    // An OAuth callback is still an OAuth callback.
    assert.equal(settings("goat2://oauth/callback?state=s&handoff=h")?.kind, "oauth_callback");
    // A desktop served from a dev server (http) has no settings scheme of its own.
    assert.equal(classifyIncomingDeepLink("http://settings/providers", "http://localhost:5733/"), null);
  });

  it("classifies and routes valid goat2://oauth/callback links and rejects invalid schemes, paths, or duplicate params", () => {
    const appUrl = "goat2://app/";
    for (const scheme of ["goat2", "goat2-dev", "goat2-preview"] as const) {
      const raw = `${scheme}://oauth/callback?state=st_123&handoff=hd_456&platform=discord`;
      const classified = classifyIncomingDeepLink(raw, appUrl);
      assert.deepEqual(classified, {
        kind: "oauth_callback",
        scheme,
        state: "st_123",
        handoff: "hd_456",
        platform: "discord",
        url: raw,
      });
      if (classified?.kind !== "oauth_callback") {
        assert.fail("expected oauth_callback deep link");
      }
      assert.equal(
        buildOAuthCallbackAppUrl(classified, appUrl),
        "goat2://app/settings/channels#state=st_123&channel_oauth=hd_456&platform=discord",
      );
    }

    // Error callback without handoff is also classified safely
    assert.deepEqual(parseOAuthCallbackDeepLink("goat2://oauth/callback?state=st_1&error=access_denied"), {
      kind: "oauth_callback",
      scheme: "goat2",
      state: "st_1",
      error: "access_denied",
      url: "goat2://oauth/callback?state=st_1&error=access_denied",
    });

    // Reject untrusted schemes, wrong hosts/paths, fragments, userinfo, missing/duplicate params
    for (const bad of [
      "https://oauth/callback?state=s&handoff=h",
      "goat://oauth/callback?state=s&handoff=h",
      "goat2-nightly://oauth/callback?state=s&handoff=h",
      "goat2://oauth/other?state=s&handoff=h",
      "goat2://oauth/callback/extra?state=s&handoff=h",
      "goat2://settings/callback?state=s&handoff=h",
      "goat2://user@oauth/callback?state=s&handoff=h",
      "goat2://oauth:1234/callback?state=s&handoff=h",
      "goat2://oauth/callback?state=s&handoff=h#frag",
      "goat2://oauth/callback?handoff=h",
      "goat2://oauth/callback?state=s",
      "goat2://oauth/callback?state=s&state=s2&handoff=h",
      "goat2://oauth/callback?state=s&handoff=h&handoff=h2",
      "goat2://oauth/callback?state=&handoff=h",
    ]) {
      assert.equal(parseOAuthCallbackDeepLink(bad), null, `expected null for ${bad}`);
      assert.equal(classifyIncomingDeepLink(bad, appUrl), null, `expected null classification for ${bad}`);
    }
  });

  it("registers protocol clients safely without hijacking goat-thread in Dev", () => {
    // Dev packaged on macOS: only goat2-dev, never hijacks goat-thread from GOAT 1.
    assert.deepEqual(
      resolveProtocolRegistrationSchemes({
        isDevelopment: true,
        isPackaged: true,
        platform: "darwin",
        env: {},
      }),
      ["goat2-dev"],
    );

    // Dev packaged with explicit opt-in: registers both.
    assert.deepEqual(
      resolveProtocolRegistrationSchemes({
        isDevelopment: true,
        isPackaged: true,
        platform: "darwin",
        env: { GOAT2_REGISTER_THREAD_PROTOCOL: "1" },
      }),
      ["goat2-dev", "goat-thread"],
    );

    // GOAT 2 (Nightly): only its own scheme, even with the opt-in inherited from the environment.
    assert.deepEqual(
      resolveProtocolRegistrationSchemes({
        isDevelopment: true,
        isPackaged: true,
        platform: "darwin",
        env: { GOAT2_REGISTER_THREAD_PROTOCOL: "1" },
        desktopScheme: "goat2-nightly",
        allowThreadProtocol: false,
      }),
      ["goat2-nightly"],
    );

    // Stable packaged: registers goat2 and goat-thread.
    assert.deepEqual(
      resolveProtocolRegistrationSchemes({
        isDevelopment: false,
        isPackaged: true,
        platform: "darwin",
        env: {},
      }),
      ["goat2", "goat-thread"],
    );

    // Unpackaged macOS Dev: skips registration so stock Electron.app is not registered.
    assert.deepEqual(
      resolveProtocolRegistrationSchemes({
        isDevelopment: true,
        isPackaged: false,
        platform: "darwin",
        env: {},
      }),
      [],
    );

    // Windows unpackaged registers with execPath + resolved entry script.
    const calls: Array<{ protocol: string; path: string | undefined; args: string[] | undefined }> = [];
    const registered = registerDefaultProtocolClients(
      {
        setAsDefaultProtocolClient(protocol, path, args) {
          calls.push({ protocol, path, args });
          return true;
        },
      },
      {
        isDevelopment: true,
        isPackaged: false,
        platform: "win32",
        env: {},
        execPath: "C:\\electron.exe",
        argv: ["C:\\electron.exe", "dist/main.js"],
        defaultApp: true,
      },
    );
    assert.deepEqual(registered, ["goat2-dev"]);
    assert.equal(calls.length, 1);
    assert.equal(calls[0]!.protocol, "goat2-dev");
    assert.equal(calls[0]!.path, "C:\\electron.exe");
    assert.equal(calls[0]!.args?.length, 1);
  });

  it("validates open-file paths as absolute local paths", () => {
    assert.equal(validateOpenFilePath("/Users/jun/demo.md", "darwin"), "/Users/jun/demo.md");
    assert.equal(validateOpenFilePath("relative/demo.md", "darwin"), null);
    assert.equal(validateOpenFilePath("//network/demo.md", "darwin"), null);
    assert.equal(validateOpenFilePath("-flag.md", "darwin"), null);
    assert.equal(validateOpenFilePath("   ", "darwin"), null);
    assert.equal(validateOpenFilePath("/Users/jun/\0bad.md", "darwin"), null);
    assert.equal(validateOpenFilePath(42, "darwin"), null);

    assert.equal(validateOpenFilePath("C:\\Users\\jun\\demo.md", "win32"), "C:\\Users\\jun\\demo.md");
    assert.equal(validateOpenFilePath("\\\\server\\share\\demo.md", "win32"), null);
    assert.equal(validateOpenFilePath("\\\\?\\C:\\demo.md", "win32"), null);
    assert.equal(validateOpenFilePath("C:relative.md", "win32"), null);
  });
});
