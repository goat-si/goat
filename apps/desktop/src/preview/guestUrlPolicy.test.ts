import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  isAllowedGuestAttachUrl,
  isAllowedGuestNavigationUrl,
} from "./guestUrlPolicy.ts";
import { validateSetCookiesPayload } from "./guestCookiePolicy.ts";

describe("guestUrlPolicy (Workstream 1b)", () => {
  it("allows strictly http:, https:, and about:blank for guest webview attach and navigation", () => {
    for (const url of [
      "https://example.com/path?q=1",
      "http://localhost:3000/",
      "http://127.0.0.1:8080/index.html",
      "about:blank",
      "",
    ]) {
      assert.equal(isAllowedGuestAttachUrl(url), true, `attach should allow ${JSON.stringify(url)}`);
      assert.equal(isAllowedGuestNavigationUrl(url), true, `nav should allow ${JSON.stringify(url)}`);
    }
  });

  it("blocks file:, javascript:, data:, blob:, chrome:, and custom app schemes on guest webviews", () => {
    for (const url of [
      "file:///etc/passwd",
      "file:///C:/Windows/System32/cmd.exe",
      "javascript:alert(1)",
      "data:text/html,<script>alert(1)</script>",
      "blob:https://example.com/uuid",
      "chrome://settings",
      "chrome-extension://abcdef/popup.html",
      "view-source:https://example.com",
      "about:srcdoc",
      "about:config",
      "goat2://app/",
      "goat2-dev://oauth/callback?state=1&handoff=2",
      "goat2-doc-viewer://doc/1",
      "goat-thread://v1/thr_1",
      "ftp://example.com/file",
      "https://example.com/\r\nInjected: 1",
    ]) {
      assert.equal(isAllowedGuestAttachUrl(url), false, `attach must block ${url}`);
      assert.equal(isAllowedGuestNavigationUrl(url), false, `nav must block ${url}`);
    }
  });

  it("blocks goat2-local-preview: unless explicitly opted in", () => {
    const localPreview = "goat2-local-preview://0123456789abcdef0123456789abcdef0123456789abcdef/index.html";
    assert.equal(isAllowedGuestAttachUrl(localPreview), false);
    assert.equal(isAllowedGuestNavigationUrl(localPreview), false);
    assert.equal(isAllowedGuestAttachUrl(localPreview, { allowLocalPreview: true }), true);
    assert.equal(isAllowedGuestNavigationUrl(localPreview, { allowLocalPreview: true }), true);
  });

  it("requires an explicit, registered browser partition and http(s) URLs on set-cookies", () => {
    const knownPartitions = new Set(["persist:goat2-browser-local-default"]);
    const isPartition = (p: string) => knownPartitions.has(p);

    assert.throws(
      () => validateSetCookiesPayload({ cookies: [{ url: "https://example.com", name: "a", value: "1" }] }, isPartition),
      /partition/i,
    );
    assert.throws(
      () =>
        validateSetCookiesPayload(
          { partition: "", cookies: [{ url: "https://example.com", name: "a", value: "1" }] },
          isPartition,
        ),
      /partition/i,
    );
    assert.throws(
      () =>
        validateSetCookiesPayload(
          { partition: "persist:unregistered", cookies: [{ url: "https://example.com", name: "a", value: "1" }] },
          isPartition,
        ),
      /partition/i,
    );
    assert.throws(
      () =>
        validateSetCookiesPayload(
          {
            partition: "persist:goat2-browser-local-default",
            cookies: [{ url: "file:///etc/passwd", name: "a", value: "1" }],
          },
          isPartition,
        ),
      /http/i,
    );

    const parsed = validateSetCookiesPayload(
      {
        partition: "persist:goat2-browser-local-default",
        cookies: [{ url: "https://example.com/", name: "sid", value: "abc", httpOnly: true, secure: true }],
      },
      isPartition,
    );
    assert.equal(parsed.partition, "persist:goat2-browser-local-default");
    assert.equal(parsed.cookies.length, 1);
    assert.equal(parsed.cookies[0]?.name, "sid");
  });
});
