import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { openExternalUrlSafe, parseSafeExternalUrl } from "./openExternal.ts";

describe("shell/openExternal", () => {
  it("accepts clean http and https URLs and rejects unsafe schemes, credentials, and control chars", () => {
    assert.equal(
      parseSafeExternalUrl("https://auth.trygoat.ai/device?code=ABCD-1234"),
      "https://auth.trygoat.ai/device?code=ABCD-1234",
    );
    assert.equal(parseSafeExternalUrl("http://127.0.0.1:4193/health"), "http://127.0.0.1:4193/health");
    assert.equal(parseSafeExternalUrl("javascript:alert(1)"), null);
    assert.equal(parseSafeExternalUrl("file:///etc/passwd"), null);
    assert.equal(parseSafeExternalUrl("data:text/html,hi"), null);
    assert.equal(parseSafeExternalUrl("https://user:pass@auth.trygoat.ai/device"), null);
    assert.equal(parseSafeExternalUrl("https://auth.trygoat.ai/\nfoo"), null);
    assert.equal(parseSafeExternalUrl("https://auth.trygoat.ai/" + "a".repeat(4100)), null);
    assert.equal(parseSafeExternalUrl(null), null);
    assert.equal(parseSafeExternalUrl(42), null);
  });

  it("invokes openFn for valid URLs and returns false on unsafe URL or openFn failure", async () => {
    const opened: string[] = [];
    const ok = await openExternalUrlSafe("https://auth.trygoat.ai/device?code=8HZE-9X0V", async (url) => {
      opened.push(url);
    });
    assert.equal(ok, true);
    assert.deepEqual(opened, ["https://auth.trygoat.ai/device?code=8HZE-9X0V"]);

    const blocked = await openExternalUrlSafe("file:///Applications/Calculator.app", async (url) => {
      opened.push(url);
    });
    assert.equal(blocked, false);
    assert.equal(opened.length, 1);

    const failed = await openExternalUrlSafe("https://auth.trygoat.ai/device", async () => {
      throw new Error("OS shell unavailable");
    });
    assert.equal(failed, false);
  });

  it("reports a failed launch with the origin and the error kind only, never the OS message", async () => {
    const reasons: string[] = [];
    const url = "https://auth.trygoat.ai/v1/oauth/google/start?code=ABCD-1234&state=secret-state-nonce";
    const report = (reason: string) => reasons.push(reason);
    const coded = Object.assign(new Error("spawn failed"), { code: "ENOENT" });
    for (const rejection of [
      new Error(`Failed to open ${url}: no application is associated with the protocol`),
      new Error("ShellExecute failed for state=secret-state-nonce code=ABCD-1234"),
      new Error(encodeURIComponent(url)),
      new Error(url.slice(0, 60)),
      coded,
      "state=secret-state-nonce",
    ]) {
      assert.equal(await openExternalUrlSafe(url, async () => Promise.reject(rejection), report), false);
    }
    assert.deepEqual(reasons, [
      "https://auth.trygoat.ai: Error",
      "https://auth.trygoat.ai: Error",
      "https://auth.trygoat.ai: Error",
      "https://auth.trygoat.ai: Error",
      "https://auth.trygoat.ai: ENOENT",
      "https://auth.trygoat.ai: non-error rejection",
    ]);
    for (const reason of reasons) assert.doesNotMatch(reason, /ABCD|secret|state|oauth|%2F/);
    reasons.length = 0;

    await openExternalUrlSafe("file:///etc/passwd", async () => undefined, report);
    assert.deepEqual(reasons, ["refused an unsafe URL"]);

    await openExternalUrlSafe("https://auth.trygoat.ai/device", async () => undefined, report);
    assert.equal(reasons.length, 1);
  });
});
