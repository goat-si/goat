import assert from "node:assert/strict";
import { test } from "node:test";
import { parsePermissionPromptResult, requestComputerUsePermissionPrompt } from "./requestPermissionPrompt.ts";

test("the Allow request reaches the host only from a trusted renderer on macOS", async () => {
  let calls = 0;
  const deps = (trusted: boolean, platform: string) => ({
    trustedInvoke: () => trusted,
    platform,
    requestHost: async () => {
      calls += 1;
      return { outcome: "no_helper", standaloneHost: true };
    },
  });
  assert.deepEqual(await requestComputerUsePermissionPrompt({}, deps(false, "darwin")), { outcome: "unsupported" });
  assert.deepEqual(await requestComputerUsePermissionPrompt({}, deps(true, "linux")), { outcome: "unsupported" });
  assert.equal(calls, 0);
  assert.deepEqual(await requestComputerUsePermissionPrompt({}, deps(true, "darwin")), {
    outcome: "no_helper",
    standaloneHost: true,
  });
  assert.equal(calls, 1);
});

test("an unreachable host answers host_unavailable instead of throwing", async () => {
  const result = await requestComputerUsePermissionPrompt({}, {
    trustedInvoke: () => true,
    platform: "darwin",
    requestHost: () => Promise.reject(new Error("ECONNREFUSED")),
  });
  assert.deepEqual(result, { outcome: "host_unavailable" });
});

test("the host answer is checked field by field", () => {
  const requested = {
    outcome: "requested",
    bundleId: "si.goat.desktop.nightly.computer-use",
    helperPath: "/Applications/GOAT 2 (Nightly).app/Contents/Helpers/GOAT 2 Computer Use (Nightly).app",
    accessibility: false,
    screenRecording: true,
    otherCopies: ["/Users/x/.goat2/computer-use-helper/GOAT Computer Use.app"],
  };
  assert.deepEqual(parsePermissionPromptResult(requested), requested);
  assert.deepEqual(parsePermissionPromptResult({ ...requested, accessibility: "no" }), { outcome: "host_unavailable" });
  assert.deepEqual(parsePermissionPromptResult({ ...requested, otherCopies: [1] }), { outcome: "host_unavailable" });
  assert.deepEqual(parsePermissionPromptResult({ outcome: "helper_unreachable" }), { outcome: "helper_unreachable" });
  assert.deepEqual(parsePermissionPromptResult({ outcome: "no_helper" }), { outcome: "host_unavailable" });
  assert.deepEqual(parsePermissionPromptResult(null), { outcome: "host_unavailable" });
  assert.deepEqual(parsePermissionPromptResult({ outcome: "granted_everything" }), { outcome: "host_unavailable" });
});

