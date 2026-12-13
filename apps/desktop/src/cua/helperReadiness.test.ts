import assert from "node:assert/strict";
import { it } from "node:test";
import {
  classifyHelperGrantRead,
  classifyPlatformReadiness,
  formatGrantReadLog,
  parseHelperHello,
  planMacHelperBuildArgs,
} from "./helperReadiness.ts";

it("parses valid protocol 1 helper hello lines and rejects malformed or unsupported versions", () => {
  const macHello = parseHelperHello(
    JSON.stringify({
      type: "hello",
      protocol: 1,
      pid: 4242,
      bundleId: "si.goat.goat2.dev.computer-use",
      features: ["watch", "frames", "sessions"],
      version: "0.69.0",
    }),
  );
  assert.deepEqual(macHello, {
    protocol: 1,
    pid: 4242,
    bundleId: "si.goat.goat2.dev.computer-use",
    version: "0.69.0",
    features: ["watch", "frames", "sessions"],
  });

  const macHelloWithGrants = parseHelperHello(
    JSON.stringify({
      type: "hello",
      protocol: 1,
      pid: 4242,
      bundleId: "si.goat.goat2.nightly.computer-use",
      features: ["watch", "frames", "sessions", "overlayAck"],
      version: "0.73.1-goat.12",
      accessibility: true,
      screenRecording: true,
      inputMonitoring: false,
    }),
  );
  assert.deepEqual(macHelloWithGrants, {
    protocol: 1,
    pid: 4242,
    bundleId: "si.goat.goat2.nightly.computer-use",
    version: "0.73.1-goat.12",
    features: ["watch", "frames", "sessions", "overlayAck"],
    accessibility: true,
    screenRecording: true,
    inputMonitoring: false,
  });

  const winHello = parseHelperHello(
    JSON.stringify({
      type: "hello",
      protocol: 1,
      pid: 8080,
      platform: "windows",
      features: ["watch", "permissions", "escapeStop", "certRenewal"],
      version: "0.69.0",
    }),
  );
  assert.deepEqual(winHello, {
    protocol: 1,
    pid: 8080,
    platform: "windows",
    version: "0.69.0",
    features: ["watch", "permissions", "escapeStop", "certRenewal"],
  });

  for (const bad of [
    "",
    "not json",
    JSON.stringify({ type: "hello", protocol: 2, pid: 10 }),
    JSON.stringify({ type: "ready", protocol: 1, pid: 10 }),
    JSON.stringify({ type: "hello", protocol: 1, pid: 0 }),
    JSON.stringify({ type: "hello", protocol: 1, pid: "10" }),
  ]) {
    assert.equal(parseHelperHello(bad), null, bad);
  }
});

it("clearly distinguishes unanswered helper from missing permissions, screen lock, and ready", () => {
  const unanswered = classifyHelperGrantRead(null, "timeout waiting for hello");
  assert.equal(unanswered.kind, "helper_unanswered");
  assert.match(unanswered.summary, /^Helper did not answer/);
  assert.deepEqual(unanswered.missingPermissions, []);

  const missingBoth = classifyHelperGrantRead({ accessibility: false, screenRecording: false });
  assert.equal(missingBoth.kind, "missing_permission");
  assert.equal(missingBoth.summary, "Missing Accessibility / Screen Recording permission");
  assert.deepEqual(missingBoth.missingPermissions, ["accessibility", "screen-recording"]);
  assert.equal(missingBoth.needsRestart, false);

  const missingScreen = classifyHelperGrantRead({ accessibility: true, screenRecording: false });
  assert.equal(missingScreen.kind, "missing_permission");
  assert.equal(missingScreen.summary, "Missing Screen Recording permission");
  assert.deepEqual(missingScreen.missingPermissions, ["screen-recording"]);

  const locked = classifyHelperGrantRead({
    accessibility: true,
    screenRecording: true,
    screenLocked: true,
  });
  assert.equal(locked.kind, "screen_locked");

  const uac = classifyHelperGrantRead({
    accessibility: true,
    screenRecording: true,
    secureDesktop: true,
  });
  assert.equal(uac.kind, "secure_desktop");

  const driverMissing = classifyHelperGrantRead({
    accessibility: true,
    screenRecording: true,
    statusCode: "driver_untrusted",
    diagnosticReason: "Driver Authenticode verification failed (publisher_mismatch).",
  });
  assert.equal(driverMissing.kind, "driver_unavailable");

  const ready = classifyHelperGrantRead({
    accessibility: true,
    screenRecording: true,
    waitedMs: 120,
  });
  assert.equal(ready.kind, "ready");
  assert.equal(ready.needsRestart, false);
});

it("formats secret-free grant read logs with sanitized control characters", () => {
  const snapshot = { accessibility: true, screenRecording: false, waitedMs: 400 };
  const classification = classifyHelperGrantRead(snapshot);
  const line = formatGrantReadLog("si.goat.goat2.dev.computer-use\n", classification, snapshot);
  assert.equal(
    line,
    "cua-grant-read bundle=si.goat.goat2.dev.computer-use kind=missing_permission accessibility=true screenRecording=false waitedMs=400",
  );
  assert.equal(line.includes("\n"), false);

  const errLine = formatGrantReadLog("si.goat.goat2.dev.computer-use", classifyHelperGrantRead(null, "eof\r\n"), null);
  assert.match(errLine, /kind=helper_unanswered/);
  assert.equal(errLine.includes("\n"), false);
});

it("plans single-arch and universal macOS helper build arguments and enforces dev-only ad-hoc", () => {
  assert.deepEqual(planMacHelperBuildArgs({ channel: "dev", arch: "arm64", adHoc: true }), [
    "--channel",
    "dev",
    "--arch",
    "arm64",
    "--ad-hoc",
  ]);
  assert.deepEqual(planMacHelperBuildArgs({ channel: "nightly", arch: "x86_64" }), [
    "--channel",
    "nightly",
    "--arch",
    "x86_64",
  ]);
  assert.deepEqual(
    planMacHelperBuildArgs({
      channel: "stable",
      arch: "universal",
      identity: "Developer ID Application: Example (U9ATA49N28)",
    }),
    [
      "--channel",
      "stable",
      "--arch",
      "universal",
      "--identity",
      "Developer ID Application: Example (U9ATA49N28)",
    ],
  );
  assert.throws(() => planMacHelperBuildArgs({ channel: "stable", arch: "arm64", adHoc: true }));
  assert.throws(() =>
    planMacHelperBuildArgs({ channel: "dev", arch: "arm64", adHoc: true, identity: "Team" }),
  );
});

it("WL-109: classifies Windows and Linux (X11, Wayland, headless) readiness without macOS TCC false positives", () => {
  // Linux hello with displayServer
  const linuxHello = parseHelperHello(
    JSON.stringify({
      type: "hello",
      protocol: 1,
      pid: 9191,
      platform: "linux",
      displayServer: "wayland",
      features: ["watch", "portal"],
      version: "0.73.1",
    }),
  );
  assert.deepEqual(linuxHello, {
    protocol: 1,
    pid: 9191,
    platform: "linux",
    displayServer: "wayland",
    version: "0.73.1",
    features: ["watch", "portal"],
  });

  // Windows ready without macOS TCC booleans true
  const winReady = classifyPlatformReadiness({
    platform: "win32",
    driverAvailable: true,
    sessionLocked: false,
    sessionActive: true,
    globalEscapeSupported: false,
  });
  assert.equal(winReady.kind, "ready");
  assert.equal(winReady.platform, "win32");
  assert.equal(winReady.globalEscapeSupported, false);
  assert.deepEqual(winReady.missingPermissions, []);

  // Windows inactive session / disconnected RDP
  const winInactive = classifyPlatformReadiness({
    platform: "win32",
    driverAvailable: true,
    sessionActive: false,
  });
  assert.equal(winInactive.kind, "session_inactive");

  // Linux headless -> display_unavailable
  const linuxHeadless = classifyPlatformReadiness({
    platform: "linux",
    env: {},
    driverAvailable: true,
  });
  assert.equal(linuxHeadless.kind, "display_unavailable");
  assert.equal(linuxHeadless.displayServer, "headless");

  // Linux Wayland with portal denied -> missing_permission with Wayland copy
  const waylandDenied = classifyPlatformReadiness({
    platform: "linux",
    env: { XDG_SESSION_TYPE: "wayland", WAYLAND_DISPLAY: "wayland-0" },
    driverAvailable: true,
    portalGranted: false,
  });
  assert.equal(waylandDenied.kind, "missing_permission");
  assert.equal(waylandDenied.displayServer, "wayland");
  assert.match(waylandDenied.summary, /Wayland/i);

  // Linux X11 ready
  const x11Ready = classifyPlatformReadiness({
    platform: "linux",
    env: { XDG_SESSION_TYPE: "x11", DISPLAY: ":0" },
    driverAvailable: true,
    sessionLocked: false,
  });
  assert.equal(x11Ready.kind, "ready");
  assert.equal(x11Ready.displayServer, "x11");

  // Direct classifyHelperGrantRead on Windows / Linux does not falsely report macOS Accessibility missing
  const winSnap = classifyHelperGrantRead({
    platform: "win32",
    accessibility: false,
    screenRecording: false,
  });
  assert.equal(winSnap.kind, "ready");
  const linuxPortalSnap = classifyHelperGrantRead({
    platform: "linux",
    displayServer: "wayland",
    accessibility: false,
    screenRecording: false,
    portalGranted: false,
  });
  assert.equal(linuxPortalSnap.kind, "missing_permission");
  assert.match(linuxPortalSnap.summary, /Wayland/i);
});
