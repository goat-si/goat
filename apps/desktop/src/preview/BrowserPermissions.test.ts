// Ports of GOAT v1 apps/desktop/src/preview/BrowserSession.test.ts:336-471 @ 916b5ccc1b2 (permission verdicts) on
// node:test, plus the GOAT 2 rule that asks deny until the needs-you dock exists.
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import {
  denyUntilDockAsks,
  installBrowserPermissions,
  type BrowserPermissionsPort,
  type PromptPermission,
} from "./BrowserPermissions.ts";

type RequestHandler = (wc: unknown, permission: string, callback: (granted: boolean) => void, details?: unknown) => void;
type CheckHandler = (wc: unknown, permission: string, origin?: string, details?: unknown) => boolean;

const install = (promptPermission: PromptPermission = denyUntilDockAsks, platform: NodeJS.Platform = "linux") => {
  let requestHandler: RequestHandler | undefined;
  let checkHandler: CheckHandler | undefined;
  const session = {
    setPermissionRequestHandler: (handler: RequestHandler) => {
      requestHandler = handler;
    },
    setPermissionCheckHandler: (handler: CheckHandler) => {
      checkHandler = handler;
    },
  };
  const port: BrowserPermissionsPort = {
    platform,
    promptPermission,
    getMediaAccessStatus: () => "granted",
    askForMediaAccess: async () => true,
    showMediaBlocked: async () => undefined,
  };
  installBrowserPermissions(session as never, port);
  assert.ok(requestHandler && checkHandler);
  const request = (permission: string, details: object = {}) =>
    new Promise<boolean>((resolve) => requestHandler!(null, permission, resolve, details));
  return { request, check: checkHandler };
};

describe("browser permissions", () => {
  it("grants preview permissions through both the request and check handlers", async () => {
    const { request, check } = install();
    for (const permission of ["clipboard-sanitized-write", "fullscreen", "pointerLock", "loopback-network"]) {
      assert.equal(await request(permission), true, `request handler should allow ${permission}`);
      assert.equal(check(null, permission), true, `check handler should allow ${permission}`);
    }
    // `clipboard-write` is not a real Electron permission — the async write API
    // uses `clipboard-sanitized-write` — so the stale name must not be granted,
    // and unrelated permissions stay denied.
    for (const permission of ["clipboard-write", "notifications", "midi", "local-network", "local-network-access"]) {
      assert.equal(await request(permission), false, `request handler should deny ${permission}`);
      assert.equal(check(null, permission), false, `check handler should deny ${permission}`);
    }
  });

  it("denies every ask until the needs-you dock exists, and remembers none of them", async () => {
    const { request, check } = install();
    assert.equal(await request("geolocation", { requestingUrl: "https://maps.test/x" }), false);
    assert.equal(await request("clipboard-read", { requestingUrl: "https://docs.test/" }), false);
    assert.equal(await request("media", { securityOrigin: "https://meet.test", mediaTypes: ["audio", "video"] }), false);
    assert.equal(await request("openExternal", { externalURL: "mailto:someone@example.com" }), false);
    assert.equal(check(null, "geolocation", "https://maps.test"), false);
    assert.equal(check(null, "media", "https://meet.test", { mediaType: "audio" }), false);
  });

  // v1 :424-471, with an answering prompt standing in for the dock.
  for (const permission of ["clipboard-read", "geolocation"] as const) {
    it(`asks once per origin before granting ${permission}`, async () => {
      const prompt = mock.fn<PromptPermission>((_requester, value, callback) =>
        callback(!value.message.startsWith("https://blocked.test")),
      );
      const { request, check } = install(prompt);
      assert.equal(check(null, permission, "https://allowed.test"), false);
      assert.equal(await request(permission, { requestingUrl: "https://allowed.test/page" }), true);
      assert.equal(await request(permission, { requestingUrl: "https://allowed.test/other" }), true);
      assert.equal(check(null, permission, "https://allowed.test"), true);
      assert.equal(await request(permission, { requestingUrl: "https://blocked.test/" }), false);
      assert.equal(await request(permission, { requestingUrl: "https://blocked.test/again" }), false);
      assert.equal(check(null, permission, "https://blocked.test"), false);
      assert.equal(prompt.mock.callCount(), 2);
      // A frame URL such as about:srcdoc cannot establish its origin.
      assert.equal(await request(permission, { requestingUrl: "about:srcdoc" }), false);
    });
  }

  it("opens custom-scheme links externally only after the user confirms", async () => {
    const prompt = mock.fn<PromptPermission>((_requester, _value, callback) => callback(true));
    const { request } = install(prompt);
    assert.equal(await request("openExternal", { externalURL: "https://example.com/" }), false);
    assert.equal(await request("openExternal", { externalURL: "javascript:alert(1)" }), false);
    assert.equal(prompt.mock.callCount(), 0);
    assert.equal(await request("openExternal", { externalURL: "mailto:someone@example.com" }), true);
    assert.equal(prompt.mock.calls[0]!.arguments[1].message, "Open this mailto link?");
  });
});
