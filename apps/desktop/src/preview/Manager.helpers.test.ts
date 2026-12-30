import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { normalizePreviewUrl } from "./previewUrl.ts";
import { PREVIEW_WEBVIEW_PREFERENCES } from "./WebviewPreferences.ts";

it("isolates the guest from preload and keeps the renderer sandbox on", () => {
  const parsed = Object.fromEntries(PREVIEW_WEBVIEW_PREFERENCES.split(",").map((pair) => pair.split("=")));
  assert.equal(parsed["contextIsolation"], "true");
  assert.equal(parsed["sandbox"], "true");
  assert.equal(parsed["nodeIntegration"], "false");
});

describe("normalizePreviewUrl", () => {
  it("adds the scheme v1 adds and refuses non-web schemes", () => {
    assert.equal(normalizePreviewUrl("localhost:3200"), "http://localhost:3200/");
    assert.equal(normalizePreviewUrl("example.com"), "https://example.com/");
    for (const url of ["", "javascript:alert(1)", "file:///etc/passwd", "data:text/html,hi"]) {
      assert.throws(() => normalizePreviewUrl(url), { _tag: "PreviewUrlNormalizationError" });
    }
  });

  it("omits credentials and underlying parse exception for an invalid address", () => {
    const input = new URL("https://example.com/");
    input.username = "fixture-user";
    input.password = "fixture-password";
    const invalid = input.href.replace(input.hostname, "example.com:bad");
    assert.throws(() => normalizePreviewUrl(invalid), (error: unknown) => {
      return error instanceof Error && error.cause === undefined && !error.message.includes(input.password);
    });
  });

  it("allows valid goat2-local-preview URLs and rejects malformed ones", () => {
    const token = "a1b2c3d4".repeat(6);
    assert.equal(
      normalizePreviewUrl(`goat2-local-preview://${token}/docs/index.html?v=1#top`),
      `goat2-local-preview://${token}/docs/index.html?v=1#top`,
    );
    for (const bad of [
      "goat2-local-preview://short-token/index.html",
      `goat2-local-preview://${"A".repeat(48)}/index.html`,
      `goat2-local-preview://user:pass@${token}/index.html`,
      `goat2-local-preview://${token}:8080/index.html`,
      "goat2-local-preview:///etc/passwd",
    ]) {
      assert.throws(() => normalizePreviewUrl(bad), { _tag: "PreviewUrlNormalizationError" });
    }
  });
});
