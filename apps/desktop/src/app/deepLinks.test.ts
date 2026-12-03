import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  classifyIncomingDeepLink,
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
    assert.deepEqual(classifyIncomingDeepLink("goat2-dev://app/settings/providers", appUrl), {
      kind: "app",
      url: "goat2-dev://app/settings/providers",
    });
    assert.equal(classifyIncomingDeepLink("goat://app/settings", appUrl), null);
    assert.equal(classifyIncomingDeepLink("https://evil.example/goat-thread", appUrl), null);
    assert.equal(classifyIncomingDeepLink(undefined, appUrl), null);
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
