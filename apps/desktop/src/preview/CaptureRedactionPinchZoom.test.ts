// Masks on a page a person pinch zoomed, in real headless Chrome: the picture shows the visual viewport, the boxes are
// measured in the layout viewport. Skipped when no Chrome or Chromium is installed.
import assert from "node:assert/strict";
import { after, before, describe, it } from "node:test";
import { openHeadlessPage, TEST_CHROME, type HeadlessPage } from "./automation/testing/headlessChrome.test.harness.ts";
import { prepareCaptureRedaction, type CaptureRedaction } from "./CaptureRedaction.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";
import { decodePngRgba } from "./pngRedaction.ts";

const FIELD = "<input type=password value=hunter2hunter2 style='position:absolute;left:310px;top:190px;width:200px;height:60px;box-sizing:border-box;border:0;background:blue;color:blue'>";

describe("masks on a pinch zoomed page", { skip: TEST_CHROME === undefined ? "no Chrome or Chromium installed" : false }, () => {
  let page: HeadlessPage;
  before(async () => {
    page = await openHeadlessPage();
    await page.sendCommand("Page.enable");
  });
  after(async () => page?.close());

  const run = async (expression: string): Promise<unknown> =>
    ((await page.sendCommand("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true })) as { result: { value: unknown } }).result.value;
  const painted = () => run("new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))");
  const pan = (x: number, y: number) =>
    page.sendCommand("Input.synthesizeScrollGesture", { x: 150, y: 150, xDistance: -x, yDistance: -y, gestureSourceType: "mouse", speed: 4000 });
  const show = async (html: string, scale: number, by: readonly [number, number]): Promise<void> => {
    const { frameTree } = (await page.sendCommand("Page.getFrameTree")) as { frameTree: { frame: { id: string } } };
    await page.sendCommand("Emulation.setPageScaleFactor", { pageScaleFactor: 1 });
    await page.sendCommand("Page.setDocumentContent", { frameId: frameTree.frame.id, html: "<!doctype html><body style='margin:0;height:3000px'>" + html });
    await page.sendCommand("Emulation.setPageScaleFactor", { pageScaleFactor: scale });
    await painted();
    if (by[0] !== 0 || by[1] !== 0) await pan(...by);
    await painted();
  };
  const picture = async (): Promise<Buffer> =>
    Buffer.from(((await page.sendCommand("Page.captureScreenshot", { format: "png" })) as { data: string }).data, "base64");
  const prepare = (): Promise<CaptureRedaction> =>
    prepareCaptureRedaction({ debuggee: page, tabId: "t", webContentsId: 1, log: () => undefined });
  const count = (png: Uint8Array, is: (r: number, g: number, b: number) => boolean): number => {
    const { rgba } = decodePngRgba(png);
    let found = 0;
    for (let at = 0; at < rgba.length; at += 4) if (is(rgba[at] ?? 0, rgba[at + 1] ?? 0, rgba[at + 2] ?? 0)) found += 1;
    return found;
  };
  const blue = (r: number, g: number, b: number): boolean => b > r + 40 && b > g + 40;
  const black = (r: number, g: number, b: number): boolean => r <= 4 && g <= 4 && b <= 4;
  const grey = (r: number, g: number, b: number): boolean => r === 0x80 && g === 0x80 && b === 0x80;

  for (const [name, html, scale, by] of [
    ["zoomed at the corner", FIELD, 1.5, [0, 0]],
    ["zoomed and moved", FIELD, 1.5, [120, 90]],
    ["zoomed far, with a part of the field outside", FIELD, 2.5, [180, 60]],
    ["in an iframe", "<iframe style='border:0;width:700px;height:400px' srcdoc=\"<body style='margin:0'>" + FIELD + "\"></iframe>", 1.5, [120, 90]],
  ] as const) {
    it("cover the whole field and little more: " + name, async () => {
      await show(html, scale, by);
      const redaction = await prepare();
      try {
        await redaction.verify();
        const png = await picture();
        await redaction.verify();
        assert.equal(count(png, blue), 0, "pre-paint blanking eliminates raw field leak");
        const field = count(png, black);
        assert.ok(field > 1_000, "the blanked field is in the picture");
        const masked = redaction.redactPng(png);
        assert.equal(count(masked, blue), 0, "a part of the field shows");
        assert.ok(count(masked, grey) < field * 1.2 + 200, "only the field is covered");
      } finally {
        await redaction.cleanup();
      }
    });
  }

  it("follow a cut of the picture, given in the points of the view", async () => {
    await show(FIELD, 1.5, [120, 90]);
    const redaction = await prepare();
    try {
      await redaction.verify();
      const cut = { x: 200, y: 100, width: 400, height: 300 };
      const at = (await run("[visualViewport.pageLeft, visualViewport.pageTop, visualViewport.scale]")) as [number, number, number];
      const { data } = (await page.sendCommand("Page.captureScreenshot", {
        format: "png",
        clip: { x: at[0] + cut.x / at[2], y: at[1] + cut.y / at[2], width: cut.width / at[2], height: cut.height / at[2], scale: at[2] },
      })) as { data: string };
      const png = Buffer.from(data, "base64");
      assert.equal(count(png, blue), 0, "pre-paint blanking eliminates raw cut leak");
      assert.ok(count(png, black) > 1_000, "the blanked field is in the cut");
      assert.equal(count(redaction.redactPng(png, { cropRect: cut }), blue), 0);
    } finally {
      await redaction.cleanup();
    }
  });

  it("a capture is void when the page is moved or zoomed while it is taken", async () => {
    for (const move of [() => pan(150, 120), () => page.sendCommand("Emulation.setPageScaleFactor", { pageScaleFactor: 2 })]) {
      await show(FIELD, 1.5, [0, 0]);
      const redaction = await prepare();
      try {
        await redaction.verify();
        await move();
        await painted();
        await assert.rejects(redaction.verify(), PreviewCaptureRedactionError);
      } finally {
        await redaction.cleanup();
      }
    }
  });
});
