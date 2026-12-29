import assert from "node:assert/strict";
import { once } from "node:events";
import { PassThrough } from "node:stream";
import { describe, it } from "node:test";
import { attachHostStartWatch, sanitizeHostErrorLine } from "./hostErrorRedaction.ts";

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

describe("attachHostStartWatch", () => {
  it("detaches stderr listeners immediately when stopped after host ready so running stderr never churns main", () => {
    const stderr = new PassThrough();
    const errors: string[] = [];
    const stop = attachHostStartWatch({
      stderr,
      earlyChunks: [],
      isCurrent: () => true,
      activeToken: () => null,
      onError: (line) => errors.push(line),
      readyTimeoutMs: 10_000,
      onTimeout: () => assert.fail("timeout should not fire"),
    });
    assert.equal(stderr.listenerCount("data"), 1);
    assert.equal(stderr.listenerCount("end"), 1);
    stderr.write("starting host\n");
    assert.deepEqual(errors, ["starting host"]);
    stop();
    assert.equal(stderr.listenerCount("data"), 0);
    assert.equal(stderr.listenerCount("end"), 0);
    stderr.write("noisy runtime stderr line after ready\n");
    assert.deepEqual(errors, ["starting host"]);
  });

  it("keeps draining stderr on pre-ready exit when keepStderr is set and detaches on stream end", async () => {
    const stderr = new PassThrough();
    const errors: string[] = [];
    const stop = attachHostStartWatch({
      stderr,
      earlyChunks: [],
      isCurrent: () => true,
      activeToken: () => null,
      onError: (line) => errors.push(line),
      readyTimeoutMs: 10_000,
      onTimeout: () => assert.fail("timeout should not fire"),
    });
    stop({ keepStderr: true });
    assert.equal(stderr.listenerCount("data"), 1);
    const ended = once(stderr, "end");
    stderr.end("fatal startup error");
    await ended;
    assert.deepEqual(errors, ["fatal startup error"]);
    assert.equal(stderr.listenerCount("data"), 0);
    assert.equal(stderr.listenerCount("end"), 0);
  });
});
