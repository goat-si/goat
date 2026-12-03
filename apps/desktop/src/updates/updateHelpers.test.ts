// Adapted from apps/desktop/src/updates/releaseNotes.test.ts:1-48 and DesktopUpdates.automatic.test.ts @ 916b5ccc1b2; channel cases are GOAT 2-specific.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
  isDesktopUpdateChannelLocked,
  resolveDefaultDesktopUpdateChannel,
  usesNightlyDesktopState,
} from "./updateChannels.ts";
import { normalizeDesktopUpdateReleaseNotes } from "./releaseNotes.ts";
import { downloadWithNetworkRetry } from "./automaticDownloadRetry.ts";

test("channel selection recognizes Dev and retains v1 preview state behavior", () => {
  assert.equal(resolveDefaultDesktopUpdateChannel("1.0.0", "si.goat.goat2.dev"), "dev");
  assert.equal(resolveDefaultDesktopUpdateChannel("1.0.0-dev.123"), "dev");
  assert.equal(resolveDefaultDesktopUpdateChannel("1.0.0-nightly.20260828.1213"), "nightly");
  assert.equal(resolveDefaultDesktopUpdateChannel("1.0.0-preview.20260828.1213"), "latest");
  assert.equal(usesNightlyDesktopState("1.0.0-preview.20260828.1213"), true);
});

test("GOAT 2 (Nightly) is locked to the nightly channel whatever its version string", () => {
  assert.equal(resolveDefaultDesktopUpdateChannel("0.0.2100", "si.goat.goat2.nightly"), "nightly");
  assert.equal(isDesktopUpdateChannelLocked("si.goat.goat2.nightly"), true);
  assert.equal(isDesktopUpdateChannelLocked("si.goat.goat2.dev"), true);
  assert.equal(isDesktopUpdateChannelLocked(undefined), false);
  assert.equal(isDesktopUpdateChannelLocked("si.goat.goat2"), false);
});

test("release notes show newest changes and count all changes", () => {
  const result = normalizeDesktopUpdateReleaseNotes(Array.from({length: 10}, (_, i) => `- fix: change ${i + 1}`).join("\n"), "1.0.0-nightly.20260828.1213", "nightly");
  assert.equal(result.releaseNotes[0]?.totalItems, 10);
  assert.equal(result.releaseNotes[0]?.items.length, 8);
  assert.equal(result.releaseNotes[0]?.items[0], "fix: change 10");
  assert.equal(result.releaseNotes[0]?.releasedAt, "2026-08-28");
});

test("automatic retry backs off only for accepted transient download failures", async () => {
  const delays: number[] = [];
  const prior: unknown[] = [];
  const failed = {errorContext: "download", message: "ECONNRESET"};
  await downloadWithNetworkRetry(async (state) => {
    prior.push(state);
    return {accepted: true, state: prior.length < 3 ? failed : {}};
  }, async (ms) => { delays.push(ms); });
  assert.deepEqual(delays, [2000, 8000]);
  assert.deepEqual(prior, [undefined, failed, failed]);
  let calls = 0;
  await downloadWithNetworkRetry(async () => { calls++; return {accepted: false, state: failed}; }, async () => { throw new Error("unexpected retry"); });
  assert.equal(calls, 1);
});

test("failure descriptions redact URLs, credentials and later lines", async () => {
  const { describeUpdateErrorCause, isAbandonedCheckFailure } = await import("./updateFailures.ts");
  const error = Object.assign(new Error("GET https://example.com/private token=abc\nsecret second line"), {code: "ECONNRESET"});
  const result = describeUpdateErrorCause(error);
  assert.match(result, /ECONNRESET/);
  assert.doesNotMatch(result, /example\.com|abc|second line/);
  assert.equal(isAbandonedCheckFailure("Cannot check for updates: timeout", "download"), true);
  assert.equal(isAbandonedCheckFailure("Cannot check for updates: timeout", "check"), false);
});
