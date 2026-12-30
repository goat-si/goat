import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import {
  DESKTOP_OAUTH_CALLBACK_SCHEMES,
  buildOAuthCallbackAppUrl,
  classifyIncomingDeepLink,
  describeIncomingDeepLink,
  parseAppThreadLink,
  parseOAuthCallbackDeepLink,
  parseThreadLinkUrl,
  registerDefaultProtocolClients,
  resolveProtocolRegistrationSchemes,
  validateOpenFilePath,
} from "./deepLinks.ts";

/** The schemes the mobile apps register for OAuth returns, read from the Rust contract that owns the list. */
function mobileOAuthSchemes(): readonly string[] {
  const source = readFileSync(new URL("../../../../crates/goat2-contracts/src/connector.rs", import.meta.url), "utf8");
  const list = /pub const CONNECTOR_MOBILE_SCHEMES: \[&str; (\d+)\] = \[([^\]]*)\];/.exec(source);
  assert.ok(list?.[1] && list[2], "CONNECTOR_MOBILE_SCHEMES is in connector.rs");
  const schemes = [...list[2].matchAll(/"([^"]+)"/g)].map((match) => match[1] ?? "");
  assert.equal(schemes.length, Number(list[1]));
  return schemes;
}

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
    // Arbitrary same-origin app URLs do not fall through to { kind: "app" }.
    assert.equal(classifyIncomingDeepLink("goat2-dev://app/inbox", appUrl), null);
    assert.equal(classifyIncomingDeepLink("goat://app/settings", appUrl), null);
    assert.equal(classifyIncomingDeepLink("https://evil.example/goat-thread", appUrl), null);
    assert.equal(classifyIncomingDeepLink(undefined, appUrl), null);
  });

  // #5665: the channel's own scheme carries thread links (GOAT 2 never registers goat-thread, mainReady.ts), and the
  // app-route form is a thread link, never a page load (it left the main window white).
  it("classifies this channel's thread links, with the machine as its own field", () => {
    const appUrl = "goat2-nightly://app/";
    const thread = (url: string) => classifyIncomingDeepLink(url, appUrl);
    assert.deepEqual(thread("goat2-nightly://threads/thr_3eb45aee"), { kind: "thread", threadId: "thr_3eb45aee", url: "goat2-nightly://threads/thr_3eb45aee" });
    assert.deepEqual(thread("goat2-nightly://app/threads/thr_3eb45aee"), { kind: "thread", threadId: "thr_3eb45aee", url: "goat2-nightly://app/threads/thr_3eb45aee" });
    // The mobile shape (environment, then thread) and a trailing slash.
    assert.equal(parseAppThreadLink("goat2-nightly://threads/5dd33751-cec2/thr_1/", appUrl)?.threadId, "thr_1");
    assert.deepEqual(thread("goat2-nightly://threads/thr_1?machine=node%3Ab"), {
      kind: "thread",
      threadId: "thr_1",
      machineId: "node:b",
      url: "goat2-nightly://threads/thr_1?machine=node%3Ab",
    });
    assert.deepEqual(parseAppThreadLink("goat2-nightly://threads/thr%3A1", appUrl), { threadId: "thr:1", machineId: null });
    const longest = "t".repeat(256);
    assert.deepEqual(parseAppThreadLink(`goat2-nightly://threads/${longest}?machine=${"n".repeat(256)}`, appUrl), {
      threadId: longest,
      machineId: "n".repeat(256),
    });

    for (const refused of [
      "goat2://threads/thr_1", // another channel's scheme never reaches this app
      "goat2-nightly://threads/",
      "goat2-nightly://threads/a/b/c",
      "goat2-nightly://app/threads/a/b",
      "goat2-nightly://other/threads/thr_1",
      "goat2-nightly://threads/thr_1?machine=a&machine=b",
      "goat2-nightly://threads/thr_1?machine=",
      "goat2-nightly://threads/thr_1?machine=a%2Fb",
      "goat2-nightly://threads/thr_1?other=1",
      "goat2-nightly://threads/thr_1#frag",
      "goat2-nightly://user@threads/thr_1",
      "goat2-nightly://threads/a%2Fb",
      "goat2-nightly://threads/a%5Cb",
      "goat2-nightly://threads/%2E%2E",
      "goat2-nightly://threads/thr%0A1",
      "goat2-nightly://threads/thr%ZZ",
      `goat2-nightly://threads/${"t".repeat(257)}`,
    ]) {
      assert.equal(parseAppThreadLink(refused, appUrl), null, refused);
    }
    // A dev renderer on http has no scheme of its own: nothing is read as a thread link.
    assert.equal(parseAppThreadLink("http://127.0.0.1:5733/threads/thr_1", "http://127.0.0.1:5733/"), null);
    // Unrecognized same-origin app routes are refused (no { kind: "app" } fallthrough).
    assert.equal(thread("goat2-nightly://app/inbox"), null);
    // An app-route thread link the thread parser refused is refused, never loaded as a page.
    for (const refused of ["goat2-nightly://app/threads/thr_1?x=1", "goat2-nightly://app/threads/a/b", "goat2-nightly://app/threads", "goat2-nightly://app/THREADS/thr_1#x"]) {
      assert.equal(thread(refused), null, refused);
    }
  });

  it("describes each received link by scheme, host and decision, never its path or query", () => {
    const appUrl = "goat2-nightly://app/";
    const describe = (url: string | undefined) => describeIncomingDeepLink(url, classifyIncomingDeepLink(url, appUrl), appUrl);
    assert.equal(describe("goat2-nightly://threads/thr_secret?machine=node"), "deep link goat2-nightly://threads: thread on another machine");
    assert.equal(describe("goat2-nightly://app/threads/thr_secret"), "deep link goat2-nightly://app: thread");
    assert.equal(describe("goat2-nightly://app/inbox"), "deep link goat2-nightly://app: ignored");
    assert.equal(describe("goat2-nightly://settings/providers"), "deep link goat2-nightly://settings: settings");
    assert.equal(describe("goat2-nightly://unknown/x?token=t0k"), "deep link goat2-nightly://unknown: ignored");
    assert.equal(describe("goat2-nightly://oauth/callback?state=s3cret&handoff=h4ndoff"), "deep link goat2-nightly://oauth: oauth callback");
    assert.equal(describe("goat2://oauth/callback?state=s3cret&handoff=h4ndoff"), "deep link goat2://oauth: ignored");
    assert.equal(describe("goat-thread://v1/thr_1"), "deep link goat-thread://v1: thread");
    assert.equal(describe("https://example.com/private?token=x"), "deep link https: ignored");
    // argv values that are not URLs (the executable, flags) are not links and are not logged.
    assert.equal(describe("/Applications/GOAT 2 (Nightly).app/Contents/MacOS/GOAT 2 (Nightly)"), null);
    assert.equal(describe("--safe-mode"), null);
    assert.equal(describe(undefined), null);
    for (const line of [describe("goat2-nightly://threads/thr_secret?machine=node"), describe("goat2://oauth/callback?state=s3cret&handoff=h4ndoff")]) {
      assert.doesNotMatch(line ?? "", /secret|s3cret|h4ndoff|node$/);
    }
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
    // A settings link with a query or fragment (such as a forged OAuth resume fragment) must be refused, never
    // fall through to { kind: "app" } and bypass evaluateAuthCallbackGate.
    for (const bypassed of [
      "goat2-nightly://app/settings/channels#state=s&channel_oauth=h",
      "goat2-nightly://app/settings/channels?state=s&channel_oauth=h",
      "goat2-nightly://app/settings/channels#state=s&channel_oauth_error=denied",
      "goat2-nightly://app/settings/providers#extra",
    ]) {
      assert.equal(settings(bypassed), null, `must refuse fallthrough for ${bypassed}`);
    }
    // An OAuth callback is still an OAuth callback when it matches the running app's own scheme.
    assert.equal(settings("goat2-nightly://oauth/callback?state=s&handoff=h")?.kind, "oauth_callback");
    // Cross-channel OAuth callback scheme is refused.
    assert.equal(settings("goat2://oauth/callback?state=s&handoff=h"), null);
    // A desktop served from a dev server (http) has no settings scheme of its own.
    assert.equal(classifyIncomingDeepLink("http://settings/providers", "http://localhost:5733/"), null);
  });

  it("classifies and routes valid goat2://oauth/callback links for own custom scheme only and rejects cross-channel or malformed links", () => {
    for (const scheme of ["goat2", "goat2-nightly", "goat2-dev", "goat2-preview"] as const) {
      const appUrl = `${scheme}://app/`;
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
        `${scheme}://app/settings/channels#state=st_123&channel_oauth=hd_456&platform=discord`,
      );
      // Cross-channel scheme mismatch must be rejected
      const otherScheme = scheme === "goat2" ? "goat2-dev" : "goat2";
      assert.equal(
        classifyIncomingDeepLink(`${otherScheme}://oauth/callback?state=st_123&handoff=hd_456`, appUrl),
        null,
      );
      assert.equal(
        buildOAuthCallbackAppUrl({ ...classified, scheme: otherScheme }, appUrl),
        null,
      );
    }

    // Canonicalize benign browser/Windows-shell redirect artifacts: exact trailing `/callback/` and bare trailing `#`.
    for (const raw of [
      "goat2://oauth/callback/?state=st_123&handoff=hd_456",
      "goat2://oauth/callback?state=st_123&handoff=hd_456#",
      "goat2://oauth/callback/?state=st_123&handoff=hd_456#",
      "GOAT2://OAUTH/callback/?state=st_123&handoff=hd_456#",
    ]) {
      const classified = classifyIncomingDeepLink(raw, "goat2://app/");
      assert.deepEqual(
        classified,
        {
          kind: "oauth_callback",
          scheme: "goat2",
          state: "st_123",
          handoff: "hd_456",
          url: "goat2://oauth/callback?state=st_123&handoff=hd_456",
        },
        raw,
      );
      if (classified?.kind !== "oauth_callback") assert.fail("expected oauth_callback");
      assert.equal(
        buildOAuthCallbackAppUrl(classified, "goat2://app/"),
        "goat2://app/settings/channels#state=st_123&channel_oauth=hd_456",
        raw,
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
      "goat2-other://oauth/callback?state=s&handoff=h",
      "goat2://oauth/other?state=s&handoff=h",
      "goat2://oauth/callback/extra?state=s&handoff=h",
      "goat2://oauth/callback/extra/..?state=s&handoff=h",
      "goat2://oauth/callback/%2e?state=s&handoff=h",
      "goat2://oauth/x/../callback?state=s&handoff=h",
      "goat2://oauth/callback//?state=s&handoff=h",
      "goat2://settings/callback?state=s&handoff=h",
      "goat2://user@oauth/callback?state=s&handoff=h",
      "goat2://oauth:1234/callback?state=s&handoff=h",
      "goat2://oauth/callback?state=s&handoff=h#frag",
      "goat2://oauth/callback/?state=s&handoff=h#frag",
      "goat2://oauth/callback?state=s&handoff=h##",
      "goat2://oauth/callback#?state=s&handoff=h",
      "goat2://oauth/callback?handoff=h",
      "goat2://oauth/callback?state=s",
      "goat2://oauth/callback?state=s&state=s2&handoff=h",
      "goat2://oauth/callback?state=s&handoff=h&handoff=h2",
      "goat2://oauth/callback?state=&handoff=h",
    ]) {
      assert.equal(parseOAuthCallbackDeepLink(bad), null, `expected null for ${bad}`);
      assert.equal(classifyIncomingDeepLink(bad, "goat2://app/"), null, `expected null classification for ${bad}`);
    }
  });

  it("accepts a shipped mobile OAuth scheme only when it is also this app's own scheme", () => {
    const mobile = mobileOAuthSchemes();
    const desktop: readonly string[] = DESKTOP_OAUTH_CALLBACK_SCHEMES;
    // The native apps' own schemes and the retired GOAT 1 scheme never reach a desktop app.
    assert.deepEqual(mobile.filter((scheme) => !desktop.includes(scheme)), ["goat2-native", "goat2-native-dev"]);
    assert.ok(!mobile.includes("goat"), "the retired scheme is not shipped");
    for (const scheme of [...mobile, "goat"]) {
      const raw = `${scheme}://oauth/callback?state=st_123&handoff=hd_456`;
      assert.equal(parseOAuthCallbackDeepLink(raw)?.scheme, desktop.includes(scheme) ? scheme : undefined, raw);
      // The connector return belongs to the phone app that started the sign-in.
      const connector = `${scheme}://oauth/connector-callback?state=st_123`;
      for (const app of desktop) {
        const kind = classifyIncomingDeepLink(raw, `${app}://app/`)?.kind;
        assert.equal(kind, scheme === app ? "oauth_callback" : undefined, `${raw} in ${app}`);
        assert.equal(classifyIncomingDeepLink(connector, `${app}://app/`), null, `${connector} in ${app}`);
      }
    }
  });

  it("returns to the current page across channels and platforms", () => {
    for (const scheme of ["goat2", "goat2-nightly", "goat2-dev", "goat2-preview"]) {
      const app = scheme + "://app/";
      for (const path of ["open", "open/", "open/#", "app/focus", "oauth/callback", "oauth/callback/", "oauth/callback#", "oauth/callback/#"]) {
        const raw = scheme.toUpperCase() + "://" + path;
        assert.equal(classifyIncomingDeepLink(raw, app)?.kind, "focus", raw);
      }
      for (const bad of ["open?code=x", "user@open", "open:3", "app/focus?code=x", "oauth/callback#x", "oauth/callback##"]) {
        assert.equal(classifyIncomingDeepLink(scheme + "://" + bad, app), null);
      }
      for (const platform of ["win32", "linux", "darwin"] as const) {
        assert.deepEqual(resolveProtocolRegistrationSchemes({ isDevelopment: true, isPackaged: true,
          platform, env: {}, desktopScheme: scheme, allowThreadProtocol: false }), [scheme]);
      }
    }
    assert.equal(classifyIncomingDeepLink("goat2-dev://open", "goat2://app/"), null);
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
    assert.equal(calls[0]!.args?.length, 2);
    assert.match(calls[0]!.args?.[0] ?? "", /dist[\\/]main\.js$/u);
    assert.equal(calls[0]!.args?.[1], "--");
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
