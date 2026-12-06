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
});
