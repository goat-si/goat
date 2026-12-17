import { describe, expect, it } from "vite-plus/test";

import { LIVE_VIEW_ADDRESS_MAX_CHARS, parseLiveViewAddress } from "./liveViewAddress";

describe("parseLiveViewAddress", () => {
  it("adds https:// to a bare host and http:// to loopback, and keeps explicit web schemes", () => {
    expect(parseLiveViewAddress("example.com")).toEqual({ ok: true, url: "https://example.com/" });
    expect(parseLiveViewAddress("  https://example.com/a?b=1#c  ")).toEqual({
      ok: true,
      url: "https://example.com/a?b=1#c",
    });
    expect(parseLiveViewAddress("localhost:3000/app")).toEqual({
      ok: true,
      url: "http://localhost:3000/app",
    });
    expect(parseLiveViewAddress("HTTP://Example.com")).toEqual({ ok: true, url: "http://example.com/" });
  });

  it("refuses every scheme that is not an http or https page", () => {
    for (const raw of [
      "javascript:alert(1)",
      " JAVASCRIPT:alert(1)",
      "javascript://%0Aalert(1)",
      "file:///etc/passwd",
      "data:text/html,hi",
      "blob:https://example.com/x",
      "about:blank",
      "chrome://settings",
      "ftp://example.com",
      "mailto:a@example.com",
    ]) {
      expect(parseLiveViewAddress(raw), raw).toEqual({ ok: false, reason: "unsupported" });
    }
  });

  it("treats a blank field as nothing to open and refuses addresses the host would reject", () => {
    expect(parseLiveViewAddress("")).toEqual({ ok: false, reason: "empty" });
    expect(parseLiveViewAddress("   ")).toEqual({ ok: false, reason: "empty" });
    const long = `https://example.com/${"a".repeat(LIVE_VIEW_ADDRESS_MAX_CHARS)}`;
    expect(parseLiveViewAddress(long)).toEqual({ ok: false, reason: "too_long" });
  });
});
