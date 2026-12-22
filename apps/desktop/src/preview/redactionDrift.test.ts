// A sensitive box that moves a little while the screenshot is taken is painted over everywhere it was; anything more is refused.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { prepareCaptureRedaction } from "./CaptureRedaction.ts";
import type { FrameVerification, RedactionRect } from "./captureRedactionPage.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";
import { decodePngRgba, encodePngRgba } from "./pngRedaction.ts";
import { MAX_REDACTION_DRIFT_PX, mergeDriftedGeometry } from "./redactionDrift.ts";
import { makeFakeCdp, TOP_FRAME, type FakeFrame } from "../test-fixtures/captureTestkit.ts";

const box = (x: number, y = 20, width = 40, height = 20): RedactionRect => ({ x, y, width, height });
const verified = (rects: RedactionRect[], over: Partial<FrameVerification> = {}): FrameVerification => ({
  ok: true, forced: 0, failures: 0, rects, childFrameRects: {}, dpr: 1, viewportWidth: 300, viewportHeight: 200, ...over,
});

const WIDTH = 300;
const white = () => encodePngRgba(WIDTH, 200, new Uint8Array(WIDTH * 200 * 4).fill(255));
const isGrey = (png: Uint8Array, x: number, y: number) => decodePngRgba(png).rgba[(y * WIDTH + x) * 4] === 0x80;

const capture = async (frames: FakeFrame[]) => {
  const cdp = makeFakeCdp({ frames });
  const redaction = await prepareCaptureRedaction({ debuggee: cdp.debuggee, tabId: "tab", webContentsId: 1, log: () => undefined, token: "t" });
  try {
    await redaction.verify();
    await redaction.verify();
    return redaction.redactPng(white());
  } finally {
    await redaction.cleanup();
  }
};

describe("a screenshot of a page that moves", () => {
  it("covers a secret where it was before, after and in between", async () => {
    const png = await capture([
      { ...TOP_FRAME, verify: [verified([box(100)]), verified([box(100)]), verified([box(130)], { sweptRects: [box(80, 20, 90)] })] },
    ]);
    for (const x of [82, 101, 131, 168]) assert.equal(isGrey(png, x, 30), true, `x=${x}`);
    assert.equal(isGrey(png, 60, 30), false);
    assert.equal(isGrey(png, 200, 30), false);
  });

  it("covers a secret inside an iframe that moved", async () => {
    const at = (x: number) => ({ childFrameRects: { child: box(x, 50, 100, 100) } });
    const png = await capture([
      { ...TOP_FRAME, verify: [verified([box(150, 50, 104, 104)]), verified([], at(150)), verified([], at(170))] },
      { frameId: "child", parentId: "top", ownerBackendNodeId: 7, verify: [verified([box(10, 10)])] },
    ]);
    for (const x of [161, 181, 218]) assert.equal(isGrey(png, x, 70), true, `x=${x}`);
    assert.equal(isGrey(png, 20, 70), false);
  });

  it("covers a secret inside an iframe that went one way and came back past where it started", async () => {
    const at = (x: number) => ({ childFrameRects: { child: box(x, 50, 100, 100) } });
    const png = await capture([
      // Painted at 200, last seen at 100.
      { ...TOP_FRAME, verify: [verified([box(150, 50, 104, 104)]), verified([], at(150)), verified([], { ...at(100), childFrameDrift: { child: 100 } })] },
      { frameId: "child", parentId: "top", ownerBackendNodeId: 7, verify: [verified([box(10, 10)])] },
    ]);
    for (let x = 210; x < 250; x += 1) assert.equal(isGrey(png, x, 70), true, `x=${x}`);
  });

  it("does not take an iframe it showed for a box that disappeared", async () => {
    const shown = verified([], { childFrameRects: { child: box(150, 50, 100, 100) } });
    await capture([
      { ...TOP_FRAME, verify: [verified([box(150, 50, 104, 104)]), shown] },
      { frameId: "child", parentId: "top", ownerBackendNodeId: 7, verify: [verified([])] },
    ]);
  });

  it("refuses a jump, a box that came or went, and a resized or rescaled page", async () => {
    const first = verified([box(10)]);
    for (const [name, last] of Object.entries({
      jump: verified([box(10 + MAX_REDACTION_DRIFT_PX + 1)]),
      gone: verified([]),
      added: verified([box(10), box(100)]),
      resized: verified([box(10)], { viewportWidth: 280 }),
      rescaled: verified([box(10)], { dpr: 2 }),
      unreadable: verified([box(Number.NaN)]),
    }))
      await assert.rejects(
        capture([{ ...TOP_FRAME, verify: [first, first, last] }]),
        (error: unknown) => error instanceof PreviewCaptureRedactionError && error.reason === "verification-mismatch",
        name,
      );
  });

  it("refuses when an iframe jumped or was replaced", () => {
    const before = { rects: [], childFrameRects: { a: box(10) }, dpr: 1, viewportWidth: 300, viewportHeight: 200 };
    assert.equal(mergeDriftedGeometry(before, verified([], { childFrameRects: { a: box(100) } })), null);
    assert.equal(mergeDriftedGeometry(before, verified([], { childFrameRects: { b: box(10) } })), null);
    assert.deepEqual(mergeDriftedGeometry(before, verified([], { childFrameRects: { a: box(14) }, childFrameDrift: { a: 9 } })), { paintRects: [], childFramePad: { a: 9 } });
  });
});
