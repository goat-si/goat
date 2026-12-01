import assert from "node:assert/strict";
import { it } from "node:test";
import {
  classifyHelperGrantRead,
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
