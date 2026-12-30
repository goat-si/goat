// Pixels of a cut screenshot, from the crop in preview/screencastCrop.ts to the page point an input is sent to.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import { cropToRegion, zoomedViewport, type CapturedImage, type CaptureViewport } from "../preview/screencastCrop.ts";
import { recordScreenshotScale, toCssPoint, toLayoutCssPoint } from "./ScreenTabVerify.ts";

const ref: AgentTabRef = { threadId: "env:t", tabId: "tab-1", generation: 1 };

/** A picture that only knows its size: DIP size, and the backing scale behind it. */
function picture(width: number, height: number, backing = 1): CapturedImage & { readonly rect?: { x: number; y: number; width: number; height: number } } {
  return {
    toPNG: () => new Uint8Array(),
    getSize: (scale) => (scale === undefined ? { width, height } : { width: width * backing, height: height * backing }),
    crop: (rect) => Object.assign(picture(rect.width, rect.height, backing), { rect }),
  };
}

const viewport = (scale: number, width: number, height: number, offsetX = 0, offsetY = 0): CaptureViewport => ({ offsetX, offsetY, scale, width, height });

test("a cut's pixels go back to the point they show, whatever the display scale, resize or pinch zoom", () => {
  const css = { width: 1920, height: 1080 };
  const region = { x: 300, y: 200, width: 400, height: 240 };
  const cases: ReadonlyArray<readonly [string, CapturedImage, CaptureViewport | undefined]> = [
    ["1x", picture(1920, 1080), viewport(1, 1920, 1080)],
    ["2x backing behind CSS sized DIPs", picture(1920, 1080, 2), viewport(1, 1920, 1080)],
    ["2x with physical DIPs", picture(3840, 2160), undefined],
    ["pinched to 200%", picture(1920, 1080), viewport(2, 960, 540, 200, 100)],
  ];
  for (const [name, image, vv] of cases) {
    const cut = cropToRegion(image, region, css, vv);
    const dip = image.getSize?.() ?? { width: 0, height: 0 };
    const rect = (cut.image as ReturnType<typeof picture>).rect;
    assert.ok(rect, name);
    const shown = zoomedViewport(vv) ?? { width: css.width, height: css.height, offsetX: 0, offsetY: 0 };
    // The cut starts where the region does, counted in the visual viewport.
    assert.ok(Math.abs((rect.x * shown.width) / dip.width + shown.offsetX - region.x) <= 1, name);
    assert.ok(Math.abs((rect.y * shown.height) / dip.height + shown.offsetY - region.y) <= 1, name);
    for (const delivered of [{ width: 400, height: 240 }, { width: 300, height: 180 }, { width: 100, height: 60 }]) {
      const source = cut.source(delivered);
      assert.ok(source, name);
      const port = { surfaceOf: () => 7 } as unknown as AutomationPort;
      recordScreenshotScale(port, ref, source.width, source.height, source.cssWidth, source.cssHeight, vv);
      for (const [px, py] of [[0, 0], [delivered.width / 2, delivered.height / 4], [delivered.width - 1, delivered.height - 1]] as const) {
        const wanted = {
          x: ((rect.x + (px * rect.width) / delivered.width) * shown.width) / dip.width,
          y: ((rect.y + (py * rect.height) / delivered.height) * shown.height) / dip.height,
        };
        const point = { x: source.cropX + px, y: source.cropY + py, coordinateSpace: "screenshot" as const };
        const got = toCssPoint(port, ref, point);
        const layout = toLayoutCssPoint(port, ref, point);
        assert.ok(got && layout && Math.abs(got.x - wanted.x) <= 0.51 && Math.abs(got.y - wanted.y) <= 0.51, name + JSON.stringify({ got, wanted }));
        assert.ok(Math.abs(layout.x - wanted.x - shown.offsetX) <= 0.51 && Math.abs(layout.y - wanted.y - shown.offsetY) <= 0.51, name);
      }
    }
  }
});

test("a screenshot pixel is refused once the tab shows another document, and is never taken as a page point", () => {
  let surface: number | null = 3;
  const port = { surfaceOf: () => surface } as unknown as AutomationPort;
  const shot = { x: 640, y: 400, coordinateSpace: "screenshot" as const };
  assert.equal(toCssPoint(port, ref, shot), null, "no screenshot yet");
  recordScreenshotScale(port, ref, 1280, 800, 1920, 1200);
  assert.deepEqual(toCssPoint(port, ref, shot), { x: 960, y: 600 });
  surface = 4;
  assert.equal(toCssPoint(port, ref, shot), null, "the page navigated");
  assert.equal(toLayoutCssPoint(port, ref, shot), null);
  assert.deepEqual(toCssPoint(port, ref, { x: 5, y: 6 }), { x: 5, y: 6 }, "a viewport point needs no screenshot");
  surface = 3;
  assert.equal(toCssPoint(port, { ...ref, generation: 2 }, shot), null, "another guest");
});
