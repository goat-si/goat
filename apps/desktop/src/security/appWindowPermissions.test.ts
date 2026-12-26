import assert from "node:assert/strict";
import { test } from "node:test";
import { isSameOriginRendererNavigation } from "../window/rendererNavigation.ts";
import {
  denyCameraInAppWindows,
  registerAppWindowPermissionsInstaller,
  type PermissionSession,
} from "./appWindowPermissions.ts";
import { installAppWindowPermissions } from "./appWindowPermissionsPolicy.ts";

type RequestHandler = NonNullable<Parameters<PermissionSession["setPermissionRequestHandler"]>[0]>;
type CheckHandler = NonNullable<Parameters<PermissionSession["setPermissionCheckHandler"]>[0]>;
type DeviceHandler = NonNullable<Parameters<PermissionSession["setDevicePermissionHandler"]>[0]>;

const APPLICATION_URL = "goat2://app/";
const APP_URL = "goat2://app/threads/thr_1";
const APP_ORIGIN = "goat2://app";

const isAppUrl = (url: string | undefined) =>
  url !== undefined && isSameOriginRendererNavigation({ applicationUrl: APPLICATION_URL, navigationUrl: url });

function createFakeSession() {
  let request: RequestHandler | null = null;
  let check: CheckHandler | null = null;
  let device: DeviceHandler | null = null;
  const listeners = new Map<string, (...args: unknown[]) => void>();
  const session: PermissionSession = {
    setPermissionRequestHandler: (handler) => void (request = handler),
    setPermissionCheckHandler: (handler) => void (check = handler),
    setDevicePermissionHandler: (handler) => void (device = handler),
    on: ((event: string, listener: (...args: unknown[]) => void) => {
      listeners.set(event, listener);
      return session;
    }) as NonNullable<PermissionSession["on"]>,
  };
  return {
    session,
    asks: (
      permission: string,
      details: Record<string, unknown> = {},
      contentsUrl: string | undefined = APP_URL,
    ): boolean => {
      let answer: boolean | undefined;
      const contents = contentsUrl === undefined ? {} : { getURL: () => contentsUrl };
      const fullDetails = {
        isMainFrame: true,
        requestingUrl: APP_URL,
        ...details,
      };
      request?.(contents as never, permission as never, (granted) => (answer = granted), fullDetails as never);
      assert.notEqual(answer, undefined, "the request must be answered");
      return answer === true;
    },
    checks: (
      permission: string,
      details: Record<string, unknown> = {},
      origin = APP_ORIGIN,
      contentsUrl: string | null = APP_URL,
    ): boolean => {
      const contents = contentsUrl === null ? null : { getURL: () => contentsUrl };
      const fullDetails = {
        isMainFrame: true,
        requestingUrl: APP_URL,
        ...details,
      };
      return check?.(contents as never, permission as never, origin, fullDetails as never) === true;
    },
    deviceInstalled: () => device !== null,
    deviceCheck: (deviceType: "usb" | "hid" | "serial") =>
      device?.({ deviceType, origin: APP_ORIGIN, device: {} as never }) ?? true,
    listeners,
  };
}

function install() {
  const fake = createFakeSession();
  installAppWindowPermissions(fake.session, { isAppUrl });
  return fake;
}

test("refuses the camera, alone or together with the microphone", () => {
  const session = install();
  assert.equal(session.asks("media", { mediaTypes: ["video"] }), false);
  assert.equal(session.asks("media", { mediaTypes: ["audio", "video"] }), false);
  assert.equal(session.asks("media", {}), false);
  assert.equal(session.checks("media", { mediaType: "video" }), false);
  assert.equal(session.checks("media", { mediaType: "unknown" }), false);
  assert.equal(session.checks("media", {}), false);
});

test("allows only the explicit app-window permission allowlist for trusted main frames", () => {
  const session = install();
  assert.equal(session.asks("media", { mediaTypes: ["audio"] }), true);
  assert.equal(session.checks("media", { mediaType: "audio" }), true);
  assert.equal(session.asks("media", { mediaTypes: [] }), true);
  for (const permission of [
    "display-capture",
    "clipboard-read",
    "clipboard-sanitized-write",
    "fullscreen",
    "local-fonts",
    "loopback-network",
    "notifications",
  ]) {
    assert.equal(session.asks(permission), true, `request must allow ${permission}`);
    assert.equal(session.checks(permission), true, `check must allow ${permission}`);
  }
  // Electron 45 populates embeddingOrigin with the top-level app origin on main-frame checks.
  assert.equal(session.checks("clipboard-read", { embeddingOrigin: "goat2://app/" }, APP_ORIGIN), true);
  assert.equal(session.checks("notifications", { embeddingOrigin: "goat2://app/" }, APP_ORIGIN), true);
  assert.equal(session.checks("media", { mediaType: "audio", embeddingOrigin: "goat2://app/" }, APP_ORIGIN), true);
  // Subframes are still denied even when embeddingOrigin matches the app origin.
  assert.equal(session.checks("clipboard-read", { isMainFrame: false, embeddingOrigin: "goat2://app/" }, APP_ORIGIN), false);
  // Permission check with null webContents (e.g. non-document check) still works for trusted origin + main frame.
  assert.equal(session.checks("notifications", { requestingUrl: undefined }, APP_ORIGIN, null), true);
});

test("denies untrusted subframes, missing isMainFrame, sandbox shells, credentials, and opaque origins", () => {
  const session = install();
  for (const permission of [
    "media",
    "display-capture",
    "clipboard-read",
    "clipboard-sanitized-write",
    "fullscreen",
    "local-fonts",
    "loopback-network",
    "notifications",
    "geolocation",
    "midi",
    "openExternal",
  ]) {
    const reqDetails = permission === "media" ? { isMainFrame: false, mediaTypes: ["audio"] } : { isMainFrame: false };
    const chkDetails = permission === "media" ? { isMainFrame: false, mediaType: "audio" } : { isMainFrame: false };
    assert.equal(session.asks(permission, reqDetails), false, `subframe request must deny ${permission}`);
    assert.equal(session.checks(permission, chkDetails), false, `subframe check must deny ${permission}`);
  }

  // Missing isMainFrame fails closed.
  assert.equal(session.asks("clipboard-read", { isMainFrame: undefined }), false);
  assert.equal(session.checks("clipboard-read", { isMainFrame: undefined }), false);

  // Untrusted embeddingOrigin fails closed even on main-frame checks.
  for (const badEmbeddingOrigin of [
    "https://evil.example/",
    "null",
    "goat2://app/live-visual-shell.html",
    "goat2://user@app/",
  ]) {
    assert.equal(
      session.checks("clipboard-read", { embeddingOrigin: badEmbeddingOrigin }, APP_ORIGIN),
      false,
      `embeddingOrigin=${badEmbeddingOrigin}`,
    );
  }

  // Untrusted sandbox shells, external URLs, empty URLs, opaque securityOrigin, and credentials fail closed.
  for (const badUrl of [
    "goat2://app/live-visual-shell.html",
    "goat2://app/doc-viewer-shell.html",
    "goat2://app/artifact-shell.html",
    "https://evil.example/",
    "http://127.0.0.1:3873/api/assets/tok-1/index.html",
    "goat2://user@app/threads/thr_1",
    "data:text/html,<h1>helper</h1>",
    "",
  ]) {
    assert.equal(session.asks("clipboard-read", { requestingUrl: badUrl }), false, `requestingUrl=${badUrl}`);
    assert.equal(session.asks("clipboard-read", {}, badUrl), false, `contentsUrl=${badUrl}`);
    assert.equal(session.asks("clipboard-read", { securityOrigin: badUrl }), false, `securityOrigin=${badUrl}`);
    assert.equal(session.checks("clipboard-read", { requestingUrl: badUrl }, APP_ORIGIN), false, `chk requestingUrl=${badUrl}`);
    assert.equal(session.checks("clipboard-read", {}, badUrl), false, `chk origin=${badUrl}`);
    assert.equal(session.checks("clipboard-read", {}, APP_ORIGIN, badUrl), false, `chk contentsUrl=${badUrl}`);
  }
  assert.equal(session.asks("clipboard-read", { securityOrigin: "null" }), false);
  assert.equal(session.checks("clipboard-read", { securityOrigin: "null" }, APP_ORIGIN), false);
});

test("denies non-allowlisted permissions even for trusted main frames", () => {
  const session = install();
  for (const permission of [
    "geolocation",
    "midi",
    "midiSysex",
    "openExternal",
    "pointerLock",
    "hid",
    "serial",
    "usb",
    "bluetooth",
    "fileSystem",
    "idle-detection",
    "window-management",
    "speaker-selection",
    "deprecated-sync-clipboard-read",
    "unknown",
  ]) {
    assert.equal(session.asks(permission), false, `request must deny ${permission}`);
    assert.equal(session.checks(permission), false, `check must deny ${permission}`);
  }
});

test("installs device permission handler and device picker listeners blocking USB/HID/serial", () => {
  const session = install();
  assert.equal(session.deviceInstalled(), true, "setDevicePermissionHandler must be installed");
  assert.equal(session.deviceCheck("usb"), false);
  assert.equal(session.deviceCheck("hid"), false);
  assert.equal(session.deviceCheck("serial"), false);

  for (const eventName of ["select-hid-device", "select-usb-device"]) {
    const listener = session.listeners.get(eventName);
    assert.equal(typeof listener, "function", `${eventName} listener must be installed`);
    let prevented = false;
    let called = false;
    listener?.({ preventDefault: () => { prevented = true; } }, {}, () => { called = true; });
    assert.equal(prevented, true);
    assert.equal(called, true);
  }

  const serialListener = session.listeners.get("select-serial-port");
  assert.equal(typeof serialListener, "function", "select-serial-port listener must be installed");
  let serialPrevented = false;
  let serialArg: unknown = "unset";
  serialListener?.({ preventDefault: () => { serialPrevented = true; } }, [], {}, (id: unknown) => { serialArg = id; });
  assert.equal(serialPrevented, true);
  assert.equal(serialArg, "");
});

test("denyCameraInAppWindows fails closed before subsystem registration and delegates once registered", () => {
  registerAppWindowPermissionsInstaller(null);
  try {
    const unregistered = createFakeSession();
    denyCameraInAppWindows(unregistered.session);
    assert.equal(unregistered.asks("clipboard-read"), false);
    assert.equal(unregistered.checks("clipboard-read"), false);
    assert.equal(unregistered.deviceInstalled(), true);
    assert.equal(unregistered.deviceCheck("usb"), false);

    registerAppWindowPermissionsInstaller((targetSession, options) =>
      installAppWindowPermissions(targetSession, { isAppUrl: options?.isAppUrl ?? isAppUrl }),
    );
    const registered = createFakeSession();
    denyCameraInAppWindows(registered.session);
    assert.equal(registered.asks("clipboard-read"), true);
    assert.equal(registered.asks("geolocation"), false);
    assert.equal(registered.asks("media", { isMainFrame: false, mediaTypes: ["audio"] }), false);
    assert.equal(registered.deviceCheck("hid"), false);
  } finally {
    registerAppWindowPermissionsInstaller(null);
  }
});
