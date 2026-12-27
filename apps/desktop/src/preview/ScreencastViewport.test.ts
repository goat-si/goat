// What a still capture shows and says of its size: the page's viewport, also when it is emulated, and the delivered pixels.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { makeArtifactPort, makeCaptureGuest, makeFakeCdp, TOP_FRAME } from "../test-fixtures/captureTestkit.ts";
import { calls, flush } from "../test-fixtures/previewTestkit.ts";
import { createPreviewManager } from "./Manager.ts";
import { decodePngRgba, encodePngRgba } from "./pngRedaction.ts";

const makePngHeader = (width: number, height: number): Buffer => {
  const buf = Buffer.alloc(33);
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(buf, 0);
  buf.writeUInt32BE(13, 8);
  buf.write("IHDR", 12, "ascii");
  buf.writeUInt32BE(width, 16);
  buf.writeUInt32BE(height, 20);
  return buf;
};

const makeManager = () => {
  let fromId: (id: number) => unknown = () => null;
  const artifacts = makeArtifactPort();
  const manager = createPreviewManager({
    fromId: (id) => fromId(id) as Electron.WebContents | null,
    platform: "darwin",
    now: () => Date.UTC(2026, 10, 29, 12),
    // discipline-allow: test-fixed-sleep the manager port's own timer, nothing here waits on it
    setTimeout: (callback, delayMs) => setTimeout(callback, delayMs),
    clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
    log: () => undefined,
  }, { artifacts });
  return { manager, artifacts, setFromId: (next: (id: number) => unknown) => { fromId = next; } };
};

const register = async (
  kit: ReturnType<typeof makeManager>,
  tabId: string,
  guest: ReturnType<typeof makeCaptureGuest>,
) => {
  await kit.manager.createTab(tabId);
  await kit.manager.registerWebview(tabId, guest.wc.id);
  // registerWebview opens the control session in the background (v1 restoreControlSession).
  await flush();
  assert.ok(kit.manager.controlSession(guest.wc.id), "control session attached");
};

describe("still capture viewport", () => {
  /** A guest whose surface keeps its own size while the page is laid out for `viewport`. */
  const guestWithViewport = (
    surface: readonly [number, number],
    viewport: readonly [number, number, number],
    page: { readonly frame?: typeof TOP_FRAME; readonly layoutMetrics?: Record<string, unknown>; readonly png?: Uint8Array } = {},
  ) => {
    const [width, height, ratio] = viewport;
    const cdp = makeFakeCdp({
      frames: [page.frame ?? TOP_FRAME],
      ...(page.layoutMetrics ? { layoutMetrics: page.layoutMetrics } : {}),
      captureScreenshot: () => ({ data: makePngHeader(width * ratio, height * ratio).toString("base64") }),
    });
    const answer = cdp.debuggee.sendCommand;
    const debuggee = {
      ...cdp.debuggee,
      sendCommand: async (method: string, params?: Record<string, unknown>, sessionId?: string) =>
        method === "Runtime.evaluate" && String(params?.["expression"]).startsWith("[innerWidth")
          ? { result: { value: [width, height, ratio, 1] } }
          : answer(method, params, sessionId),
    };
    const png = page.png ?? makePngHeader(...surface);
    return makeCaptureGuest({
      cdp: { ...cdp, debuggee } as unknown as typeof cdp,
      capturePage: async () => ({ toPNG: () => png, getSize: () => ({ width: surface[0], height: surface[1] }) }),
    });
  };
  const capturedSize = (png: Uint8Array) => [Buffer.from(png).readUInt32BE(16), Buffer.from(png).readUInt32BE(20)];

  it("saves an emulated 1240x780 viewport without the rest of a larger or smaller guest surface", async () => {
    for (const surface of [[1280, 800], [800, 500], [1240, 700]] as const) {
      const kit = makeManager();
      const guest = guestWithViewport(surface, [1240, 780, 1]);
      kit.setFromId(() => guest.wc);
      await register(kit, "tab_strip", guest);
      await kit.manager.captureScreenshot("tab_strip");
      const [saved] = calls(kit.artifacts.writeFile);
      assert.deepEqual(capturedSize(saved?.[1] as Uint8Array), [1240, 780], `surface ${surface.join("x")}`);
    }
  });

  it("keeps the guest surface when it already shows the viewport", async () => {
    const kit = makeManager();
    const guest = guestWithViewport([1920, 1201], [1280, 800, 1.5]);
    kit.setFromId(() => guest.wc);
    await register(kit, "tab_whole", guest);
    await kit.manager.captureScreenshot("tab_whole");
    assert.ok(!guest.cdp.commands.some((c) => c.method === "Page.captureScreenshot"));
  });

  it("counts the scrollbar in the CSS size, so a mask at the right edge stays on its field", async () => {
    const kit = makeManager();
    const [width, height] = [1280, 800];
    const field = { x: 1200, y: 100, width: 40, height: 20 };
    const guest = guestWithViewport([width, height], [width, height, 1], {
      frame: { ...TOP_FRAME, verify: [{ ok: true, forced: 0, failures: 0, rects: [field], childFrameRects: {}, dpr: 1, viewportWidth: width, viewportHeight: height }] },
      layoutMetrics: { cssLayoutViewport: { clientWidth: 1265, clientHeight: 800 } },
      png: encodePngRgba(width, height, new Uint8Array(width * height * 4).fill(255)),
    });
    kit.setFromId(() => guest.wc);
    await register(kit, "tab_scrollbar", guest);
    const shot = await kit.manager.screencast.captureRedactedPng("tab_scrollbar");
    assert.deepEqual([shot.width, shot.cssWidth, shot.cssHeight, shot.dpr], [1280, 1280, 800, 1]);
    const { rgba } = decodePngRgba(shot.png);
    const gray = (x: number) => rgba[(110 * width + x) * 4] === 128;
    assert.deepEqual([gray(field.x), gray(field.x + field.width - 1), gray(field.x + field.width + 8)], [true, true, false]);
  });

  it("places masks in what a pinch zoomed page shows, for an agent and for a person", async () => {
    const kit = makeManager();
    const [width, height] = [1280, 800];
    const field = { x: 300, y: 150, width: 100, height: 40 };
    const guest = guestWithViewport([width, height], [width, height, 1], {
      frame: { ...TOP_FRAME, verify: [{ ok: true, forced: 0, failures: 0, rects: [field], childFrameRects: {}, dpr: 1, viewportWidth: width, viewportHeight: height, pinch: { x: 200, y: 100, scale: 2 } }] },
      layoutMetrics: {
        cssLayoutViewport: { clientWidth: width, clientHeight: height },
        cssVisualViewport: { offsetX: 200, offsetY: 100, clientWidth: 640, clientHeight: 400, scale: 2 },
      },
      png: encodePngRgba(width, height, new Uint8Array(width * height * 4).fill(255)),
    });
    kit.setFromId(() => guest.wc);
    await register(kit, "tab_pinch", guest);
    const { png } = await kit.manager.screencast.captureRedactedPng("tab_pinch");
    await kit.manager.captureScreenshot("tab_pinch");
    const [saved] = calls(kit.artifacts.writeFile);
    for (const picture of [png, saved?.[1] as Uint8Array]) {
      const { rgba } = decodePngRgba(picture);
      const gray = (x: number, y: number) => rgba[(y * width + x) * 4] === 128;
      // (300 - 200) * 2 and (150 - 100) * 2, twice as large.
      assert.deepEqual([gray(200, 100), gray(399, 179), gray(190, 140), gray(410, 140), gray(300, 190)], [true, true, false, false, false]);
    }
  });

  it("reports the pixel ratio of the delivered picture after every resize", async () => {
    const kit = makeManager();
    const sized = (width: number, height: number): any => ({
      getSize: () => ({ width, height }),
      resize: ({ width: w, height: h }: { width: number; height: number }) => sized(w, h),
      // Too large for the budget until the picture is at most 1024 px wide.
      toPNG: () => Buffer.concat([makePngHeader(width, height), Buffer.alloc(width > 1024 ? 40_000 : 100)]),
    });
    const cdp = makeFakeCdp({ frames: [TOP_FRAME], layoutMetrics: { cssLayoutViewport: { clientWidth: 1280, clientHeight: 800 } } });
    const guest = makeCaptureGuest({ cdp, capturePage: async () => sized(2560, 1600) });
    kit.setFromId(() => guest.wc);
    await register(kit, "tab_ratio", guest);
    const shot = await kit.manager.screencast.captureRedactedPng("tab_ratio", { maxBytes: 20_000 });
    assert.deepEqual(capturedSize(shot.png), [shot.width, shot.height]);
    assert.deepEqual([shot.width, shot.height, shot.cssWidth, shot.cssHeight, shot.dpr], [960, 600, 1280, 800, 0.75]);
  });
});
