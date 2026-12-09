import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { sanitizeHostErrorLine } from "./hostErrorRedaction.ts";

describe("sanitizeHostErrorLine", () => {
  it("preserves safe port conflict and spawn diagnostic lines", () => {
    assert.equal(
      sanitizeHostErrorLine("  port 4193 is already used by another process\n"),
      "port 4193 is already used by another process",
    );
  });

  it("redacts Bearer tokens, sk- keys, token= queries, and the active host token", () => {
    const token = "goat2_live_secret_token_9876543210";
    const line = `auth failed with Bearer eyJhbGciOi.payload.sig and sk-proj-1234567890abcdef and ?token=abc123xyz using ${token}`;
    const sanitized = sanitizeHostErrorLine(line, token);
    assert.ok(sanitized !== null);
    assert.equal(sanitized.includes("eyJhbGciOi"), false);
    assert.equal(sanitized.includes("sk-proj-1234567890abcdef"), false);
    assert.equal(sanitized.includes("abc123xyz"), false);
    assert.equal(sanitized.includes(token), false);
    assert.equal(sanitized.includes("[REDACTED]"), true);
  });

  it("caps long lines and drops blank/control-only lines", () => {
    assert.equal(sanitizeHostErrorLine("   \u0000\u0007\n"), null);
    const longLine = "port conflict: " + "x".repeat(300);
    const out = sanitizeHostErrorLine(longLine);
    assert.ok(out !== null && out.length <= 240);
  });
});
