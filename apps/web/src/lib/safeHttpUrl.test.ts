import { describe, expect, it } from "vitest";
import { safeHttpUrl } from "./safeHttpUrl.ts";

describe("safeHttpUrl", () => {
  it("accepts valid http and https URLs", () => {
    expect(safeHttpUrl("https://github.com/goat-si/goat/pull/42")).toBe(
      "https://github.com/goat-si/goat/pull/42",
    );
    expect(safeHttpUrl("https://github.com/org/repo/pull/1?tab=files#diff-1")).toBe(
      "https://github.com/org/repo/pull/1?tab=files#diff-1",
    );
    expect(safeHttpUrl("http://localhost:8080/docs")).toBe("http://localhost:8080/docs");
    expect(safeHttpUrl("http://127.0.0.1:4193/auth")).toBe("http://127.0.0.1:4193/auth");
    expect(safeHttpUrl("HTTPS://EXAMPLE.COM/path")).toBe("https://example.com/path");
  });

  it("rejects non-http(s) schemes, credentials, control chars, whitespace, and malformed values", () => {
    const rejected: unknown[] = [
      null,
      undefined,
      123,
      {},
      "",
      "   ",
      "javascript:alert(1)",
      "JAVASCRIPT:alert(1)",
      "java\tscript:alert(1)",
      "java\nscript:alert(1)",
      "data:text/html,<script>alert(1)</script>",
      "file:///etc/passwd",
      "tel:123",
      "mailto:user@example.com",
      "blob:https://example.com/1234",
      "goat2://app/settings",
      "//evil.example/protocol-relative",
      "/relative/path",
      "https://user:pass@evil.example/path",
      "https://user@evil.example/path",
      "https://:pass@evil.example/path",
      " https://github.com/org/repo",
      "https://github.com/org/repo ",
      "https://github.com/org/repo\r\nX-Injected: 1",
      "https://github.com/org/repo\u0000",
      "https://github.com/org/with space",
      "https://",
      "http://",
    ];
    for (const candidate of rejected) {
      expect(safeHttpUrl(candidate), `expected rejected: ${String(candidate)}`).toBeNull();
    }
  });
});
