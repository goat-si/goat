// Pixels of a cut screenshot, from the crop in preview/screencastCrop.ts to the page point an input is sent to.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import { cropToRegion, zoomedViewport, type CapturedImage, type CaptureViewport } from "../preview/screencastCrop.ts";
import { serveRequest } from "./ScreenRelay.ts";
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

test("a region that reaches past the picture is cut at its edges", () => {
  const cut = cropToRegion(picture(1000, 700), { x: 900, y: 650, width: 400, height: 400 }, { width: 1000, height: 700 }, undefined);
  assert.deepEqual((cut.image as ReturnType<typeof picture>).rect, { x: 900, y: 650, width: 100, height: 50 });
  assert.deepEqual(cut.source({ width: 100, height: 50 }), { width: 1000, height: 700, cssWidth: 1000, cssHeight: 700, cropX: 900, cropY: 650 });
  // Pinched: the region starts left of what is shown.
  const left = cropToRegion(picture(1000, 700), { x: 100, y: 100, width: 300, height: 200 }, { width: 1000, height: 700 }, viewport(2, 500, 350, 200, 100));
  assert.deepEqual((left.image as ReturnType<typeof picture>).rect, { x: 0, y: 0, width: 400, height: 400 });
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

test("the screenshot reply says where a region lies, and only then records its scale", async () => {
  const source = { width: 1920, height: 1080, cssWidth: 1920, cssHeight: 1080, cropX: 300, cropY: 200 };
  const captured = { png: new Uint8Array([1]), width: 400, height: 240, cssWidth: 400, cssHeight: 240, mimeType: "image/png" as const };
  const replies = [{ ...captured, width: 1280, height: 720, cssWidth: 1920, cssHeight: 1080 }, { ...captured }, { ...captured, source }];
  const port = { surfaceOf: () => 1, capturePng: () => Promise.resolve(replies.shift()) } as unknown as AutomationPort;
  const shoot = async (id: string, region?: object) => {
    const outcome = await serveRequest(port, id as never, { op: "screenshot", tabRef: ref, ...(region ? { region } : {}) }, 60_000, () => 0);
    assert.equal(outcome.kind, "ok");
    return outcome.kind === "ok" ? (outcome.value as Record<string, unknown>) : {};
  };
  const pixel = { x: 64, y: 36, coordinateSpace: "screenshot" as const };
  const region = { x: 300, y: 200, width: 400, height: 240 };
  await shoot("r1");
  assert.deepEqual(toCssPoint(port, ref, pixel), { x: 96, y: 54 });
  assert.equal("cropX" in (await shoot("r2", region)), false);
  assert.deepEqual(toCssPoint(port, ref, pixel), { x: 96, y: 54 }, "a region without its place leaves the scale alone");
  const value = await shoot("r3", region);
  assert.deepEqual(
    [value["sourceWidth"], value["sourceHeight"], value["sourceCssWidth"], value["sourceCssHeight"], value["cropX"], value["cropY"]],
    [1920, 1080, 1920, 1080, 300, 200],
  );
  assert.deepEqual(toCssPoint(port, ref, pixel), { x: 64, y: 36 });
});
