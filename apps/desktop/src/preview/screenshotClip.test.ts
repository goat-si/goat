import assert from "node:assert/strict";
import { test } from "node:test";
import { openHeadlessPage, TEST_CHROME } from "./automation/testing/headlessChrome.test.harness.ts";
import { prepareCaptureRedaction } from "./CaptureRedaction.ts";
import { decodePngRgba } from "./pngRedaction.ts";
import { screenshotClip, surfaceMissesViewport } from "./screenshotClip.ts";
import { emulationPlan } from "../screen/ScreenTabEmulate.ts";

test("the emulated CDP clip covers the right edge and masks below the fold", {
  skip: TEST_CHROME === undefined && "requires the desktop Chromium test fixture",
}, async () => {
  const page = await openHeadlessPage();
  try {
    const { frameTree } = await page.sendCommand("Page.getFrameTree") as { frameTree: { frame: { id: string } } };
    for (const viewport of [
      { width: 1440, height: 900, deviceScaleFactor: 1 },
      { width: 390, height: 844, deviceScaleFactor: 2, isMobile: true },
    ]) {
      for (const step of emulationPlan(null, { viewport }, "system")) await page.sendCommand(step.method, step.params);
      await page.sendCommand("Emulation.setScriptExecutionDisabled", { value: true });
      await page.sendCommand("Page.setDocumentContent", {
        frameId: frameTree.frame.id,
        html: `<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1">
          <style>
          body { margin:0; height:1200px; background:#eeeff3; font:24px sans-serif }
          header { padding:2em; color:white; background:#174472 }
          aside { position:absolute; right:0; top:0; height:1200px; width:40px; background:blue }
          input { position:absolute; top:1040px; left:16px; width:200px; height:50px; background:red }
          @media(max-width:500px) { header { background:#126655 } }
          </style>
          <header>GOAT Browser<br>${viewport.width} × ${viewport.height} at ${viewport.deviceScaleFactor}×</header>
          <input type=password value="masked"><aside></aside>
          <noscript><span style="position:absolute;top:1110px;left:16px">4111 1111 1111 1111</span></noscript>`,
      });
      // The fallback stays painted after script execution is restored.
      await page.sendCommand("Emulation.setScriptExecutionDisabled", { value: false });
      // Wait for the viewport resize and document replacement to paint before freezing.
      await page.sendCommand("Runtime.evaluate", {
        expression: "new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))",
        awaitPromise: true,
      });
      for (const fullPage of [false, true]) {
        const clip = screenshotClip(await page.sendCommand("Page.getLayoutMetrics"), viewport, fullPage);
        const redaction = await prepareCaptureRedaction({
          debuggee: page, tabId: "fixture", webContentsId: 1, log: () => undefined,
          ...(fullPage ? { documentSize: clip } : {}),
        });
        try {
          await redaction.verify();
          const { data } = await page.sendCommand("Page.captureScreenshot", { format: "png", captureBeyondViewport: fullPage, fromSurface: true, clip }) as { data: string };
          await redaction.verify();
          const png = redaction.redactPng(Buffer.from(data, "base64"), { cssWidth: clip.width, cssHeight: clip.height });
          const { width, height, rgba } = decodePngRgba(png);
          const factor = viewport.deviceScaleFactor;
          assert.deepEqual([width, height], [clip.width * factor, (fullPage ? 1200 : viewport.height) * factor]);
          const pixel = (x: number, y: number) => [...rgba.slice((y * width + x) * 4, (y * width + x) * 4 + 3)];
          assert.deepEqual(pixel(width - 24 * factor, height - 4), [0, 0, 255]);
          if (fullPage) {
            assert.deepEqual(pixel(60 * factor, 1060 * factor), [128, 128, 128]);
            assert.deepEqual(pixel(30 * factor, 1120 * factor), [128, 128, 128]);
          }
        } finally {
          await redaction.cleanup();
        }
      }
    }
  } finally {
    await page.close();
  }
});

test("a page sized by its screen fills an emulated 1240x780 capture", {
  skip: TEST_CHROME === undefined && "requires the desktop Chromium test fixture",
}, async () => {
  const page = await openHeadlessPage();
  try {
    const viewport = { width: 1240, height: 780, deviceScaleFactor: 1 };
    for (const step of emulationPlan(null, { viewport }, "system")) await page.sendCommand(step.method, step.params);
    await page.sendCommand("Runtime.evaluate", {
      expression: `document.body.style.cssText = "margin:0;background:red";
        const app = document.body.appendChild(document.createElement("div"));
        app.style.cssText = "background:blue;width:" + screen.width + "px;height:" + screen.height + "px";
        new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))`,
      awaitPromise: true,
    });
    const clip = screenshotClip(await page.sendCommand("Page.getLayoutMetrics"), viewport, false);
    const { data } = await page.sendCommand("Page.captureScreenshot", { format: "png", captureBeyondViewport: false, fromSurface: true, clip }) as { data: string };
    const { width, height, rgba } = decodePngRgba(Buffer.from(data, "base64"));
    assert.deepEqual([width, height], [1240, 780]);
    let blank = 0;
    for (let at = 0; at < rgba.length; at += 4) if (rgba[at + 2] !== 255 || rgba[at] !== 0) blank += 1;
    assert.equal(blank, 0);
  } finally {
    await page.close();
  }
});

test("a surface is compared with the viewport the page shows, also when it is zoomed", {
  skip: TEST_CHROME === undefined && "requires the desktop Chromium test fixture",
}, async () => {
  const page = await openHeadlessPage();
  try {
    const timers = {
      // discipline-allow: test-fixed-sleep the port's timer, only the upper bound on the page's answer
      setTimeout: (run: () => void, ms: number) => setTimeout(run, ms),
      clearTimeout: (id: unknown) => clearTimeout(id as NodeJS.Timeout),
    };
    const misses = (width: number, height: number) => surfaceMissesViewport(page, timers, { width, height }, () => null);
    await page.sendCommand("Emulation.setDeviceMetricsOverride", { width: 1240, height: 780, deviceScaleFactor: 1, mobile: false });
    assert.deepEqual([await misses(1240, 780), await misses(1280, 800)], [false, true]);
    await page.sendCommand("Emulation.setPageScaleFactor", { pageScaleFactor: 2 });
    assert.deepEqual([await misses(1240, 780), await misses(1280, 800)], [false, true]);
  } finally {
    await page.close();
  }
});
