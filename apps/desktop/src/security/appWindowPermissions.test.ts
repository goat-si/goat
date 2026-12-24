import assert from "node:assert/strict";
import { test } from "node:test";
import { denyCameraInAppWindows } from "./appWindowPermissions.ts";

type Session = Parameters<typeof denyCameraInAppWindows>[0];
type RequestHandler = NonNullable<Parameters<Session["setPermissionRequestHandler"]>[0]>;
type CheckHandler = NonNullable<Parameters<Session["setPermissionCheckHandler"]>[0]>;

function install() {
  let request: RequestHandler | null = null;
  let check: CheckHandler | null = null;
  denyCameraInAppWindows({
    setPermissionRequestHandler: (handler) => void (request = handler),
    setPermissionCheckHandler: (handler) => void (check = handler),
  });
  return {
    asks: (permission: string, details: object = {}): boolean => {
      let answer: boolean | undefined;
      request?.({} as never, permission as never, (granted) => (answer = granted), details as never);
      assert.notEqual(answer, undefined, "the request must be answered");
      return answer === true;
    },
    checks: (permission: string, details: object = {}): boolean =>
      check?.(null, permission as never, "goat2://app", details as never) === true,
  };
}

test("refuses the camera, alone or together with the microphone", () => {
  const session = install();
  assert.equal(session.asks("media", { mediaTypes: ["video"] }), false);
  assert.equal(session.asks("media", { mediaTypes: ["audio", "video"] }), false);
  assert.equal(session.checks("media", { mediaType: "video" }), false);
});

test("keeps voice input, tab recording and every other permission", () => {
  const session = install();
  assert.equal(session.asks("media", { mediaTypes: ["audio"] }), true);
  assert.equal(session.checks("media", { mediaType: "audio" }), true);
  assert.equal(session.asks("media", { mediaTypes: [] }), true);
  assert.equal(session.asks("display-capture"), true);
  for (const permission of ["clipboard-read", "clipboard-sanitized-write", "fullscreen", "notifications"]) {
    assert.equal(session.asks(permission), true, permission);
    assert.equal(session.checks(permission), true, permission);
  }
});

test("keeps refusing the synchronous clipboard read, as Electron does without a handler", () => {
  assert.equal(install().checks("deprecated-sync-clipboard-read"), false);
});
