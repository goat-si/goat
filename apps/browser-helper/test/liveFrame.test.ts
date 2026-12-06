import { describe, expect, it } from "vitest";
import { ScreenshotRedactionError } from "../src/screenshotRedaction.ts";
import { createManager } from "./fakeBrowserFixture.ts";

describe("browser-helper live_frame", () => {
  it("returns bounded redacted JPEG with zero title/URL and fails closed on redaction or oversize", async () => {
    const { manager, harness } = createManager();
    const opened = await manager.handleTabRequest({
      id: "lf-open-1",
      threadKey: "env:t1",
      request: { op: "open", url: "https://secret-bank.example/account" },
    });
    const ref = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    const page = harness.pages[0];
    expect(ref).toBeDefined();
    expect(page).toBeDefined();
    if (!ref || !page) return;

    // 1. Happy path: returns JPEG with valid SOI, bounded dimensions, and zero url/title keys.
    let seenOpts: { maxWidth: number; quality: number; maxBytes: number } | undefined;
    page.liveFrameHook = async (_timeoutMs, opts) => {
      seenOpts = opts;
      return { jpeg: Buffer.from([0xff, 0xd8, 0xff, 0xd9]), width: 720, height: 450 };
    };
    const okRes = await manager.handleTabRequest({
      id: "lf-ok",
      threadKey: "env:t1",
      request: { op: "live_frame", tabRef: ref, maxWidth: 720, quality: 68 },
    });
    expect(okRes.outcome.kind).toBe("ok");
    expect(seenOpts).toEqual({ maxWidth: 720, quality: 68, maxBytes: 256 * 1024 });
    if (okRes.outcome.kind === "ok") {
      const val = okRes.outcome.value as Record<string, unknown>;
      expect(val["mimeType"]).toBe("image/jpeg");
      expect(val["width"]).toBe(720);
      expect(val["height"]).toBe(450);
      expect(typeof val["base64"]).toBe("string");
      expect("url" in val).toBe(false);
      expect("title" in val).toBe(false);
    }

    // 2. Redaction error fails closed with redaction_refused.
    page.liveFrameHook = async () => {
      throw new ScreenshotRedactionError("verification-mismatch", "secret mask failed");
    };
    const redactionFail = await manager.handleTabRequest({
      id: "lf-redact-fail",
      threadKey: "env:t1",
      request: { op: "live_frame", tabRef: ref },
    });
    expect(redactionFail.outcome).toEqual({ kind: "refused", reason: "redaction_refused" });

    // 3. Oversized JPEG (> 256 KiB) refuses image_too_large.
    const huge = Buffer.alloc(256 * 1024 + 1, 0xaa);
    huge[0] = 0xff;
    huge[1] = 0xd8;
    page.liveFrameHook = async () => ({ jpeg: huge, width: 720, height: 450 });
    const tooBig = await manager.handleTabRequest({
      id: "lf-too-big",
      threadKey: "env:t1",
      request: { op: "live_frame", tabRef: ref },
    });
    expect(tooBig.outcome).toEqual({ kind: "refused", reason: "image_too_large" });

    // 4. Invalid magic bytes (non-JPEG) refuses unavailable.
    page.liveFrameHook = async () => ({ jpeg: Buffer.from([0x89, 0x50, 0x4e, 0x47]), width: 720, height: 450 });
    const badMagic = await manager.handleTabRequest({
      id: "lf-bad-magic",
      threadKey: "env:t1",
      request: { op: "live_frame", tabRef: ref },
    });
    expect(badMagic.outcome).toEqual({ kind: "refused", reason: "unavailable" });

    // 5. Out-of-bounds params refuse params_not_allowed before touching page.
    for (const bad of [
      { op: "live_frame", tabRef: ref, maxWidth: 8 },
      { op: "live_frame", tabRef: ref, maxWidth: 961 },
      { op: "live_frame", tabRef: ref, quality: 0 },
      { op: "live_frame", tabRef: ref, quality: 101 },
      { op: "live_frame", tabRef: ref, allowHumanOwner: "yes" },
    ]) {
      const res = await manager.handleTabRequest({
        id: `lf-bad-${JSON.stringify(bad)}`,
        threadKey: "env:t1",
        request: bad,
      });
      expect(res.outcome).toEqual({ kind: "refused", reason: "params_not_allowed" });
    }

    await manager.shutdown();
  });
});
