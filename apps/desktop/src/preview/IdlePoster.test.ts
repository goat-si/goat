// GOAT 2 P4-E: the hibernation poster of a tab inside its begun idle close. Taken with the screenshot redaction
// pipeline, quietly (never published as `capturing`, which would make the renderer protect the tab it is putting to
// sleep), and skipped (null) for any page where the shared secret ruleset hid something: fail closed.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createPreviewManager } from "./Manager.ts";
import type { PreviewPort } from "./previewPort.ts";
import { IDLE_POSTER_MAX_BYTES } from "./Screencast.ts";
import { makeArtifactPort, makeCaptureGuest, makeFakeCdp, TOP_FRAME } from "../test-fixtures/captureTestkit.ts";
import { flush } from "../test-fixtures/previewTestkit.ts";

/** A captured frame; jpegBytes(width) sets how large its JPEG at that width is (default: a few bytes). */
const jpegImage = (width: number, height: number, jpegBytes?: (width: number) => number) => {
  const image = {
    isEmpty: () => false,
    toPNG: () => Buffer.from("png"),
    getSize: () => ({ width, height }),
    toJPEG: (_quality: number) =>
      jpegBytes ? Buffer.alloc(jpegBytes(width), 1) : Buffer.from(`jpeg-${width}x${height}`),
    resize: ({ width: w, height: h }: { width?: number; height?: number }) =>
      jpegImage(w ?? width, h ?? height, jpegBytes),
  };
  return image;
};

const setup = async (
  options: {
    readonly frames?: Parameters<typeof makeFakeCdp>[0]["frames"];
    readonly url?: string;
    readonly capture?: { readonly width: number; readonly height: number; readonly jpegBytes?: (width: number) => number };
  } = {},
) => {
  const logs: string[] = [];
  const cdp = makeFakeCdp({ frames: options.frames ?? [TOP_FRAME] });
  const capture = options.capture ?? { width: 1280, height: 800 };
  const guest = makeCaptureGuest({ cdp, capturePage: async () => jpegImage(capture.width, capture.height, capture.jpegBytes) });
  if (options.url !== undefined) guest.wc.getURL = () => options.url!;
  const port: PreviewPort = {
    fromId: (id) => (id === guest.wc.id ? (guest.wc as unknown as Electron.WebContents) : null),
    platform: "darwin",
    now: () => Date.UTC(2026, 11, 9, 12),
    // discipline-allow: test-fixed-sleep the port's timer, passed through as Screencast.test.ts does (capture retries wait on it); no test sleeps
    setTimeout: (callback, delayMs) => setTimeout(callback, delayMs),
    clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
    log: (line) => logs.push(line),
  };
  const manager = createPreviewManager(port, { artifacts: makeArtifactPort() });
  const capturing: boolean[] = [];
  manager.subscribeStateChanges((_tabId, state) => { if (state) capturing.push(state.capturing); });
  await manager.createTab("tab_1");
  await manager.registerWebview("tab_1", guest.wc.id);
  await flush();
  assert.ok(manager.controlSession(guest.wc.id), "control session attached");
  const reserved: string[] = [];
  const begin = async () => {
    const id = await manager.reserveIdleTabClose("tab_1", guest.wc.id, 1);
    assert.ok(id, "idle close reserved");
    reserved.push(id);
    assert.equal(await manager.beginIdleTabCleanup("tab_1", id, 1), true);
    return id;
  };
  /** Ends any reservation a test left open (its 60 s expiry timer would hold the run). */
  const done = async () => { for (const id of reserved) await manager.cancelIdleTabClose("tab_1", id, 1); };
  return { manager, guest, logs, capturing, begin, done };
};

describe("hibernation poster", () => {
  it("returns a redacted JPEG for a plain page without ever publishing capturing", async () => {
    const kit = await setup({ capture: { width: 1800, height: 1000 } });
    const id = await kit.begin();
    kit.capturing.length = 0;
    const poster = await kit.manager.captureIdleTabPoster("tab_1", id, 1);
    assert.ok(poster, "poster taken");
    assert.match(poster.dataUrl, /^data:image\/jpeg;base64,/);
    // A Retina-wide frame is kept at 1280 px, so the woken tab's poster is not a blurry 640 px stretch.
    assert.equal(Buffer.from(poster.dataUrl.split(",")[1]!, "base64").toString(), "jpeg-1280x711");
    assert.deepEqual({ width: poster.width, height: poster.height }, { width: 1280, height: 711 });
    assert.ok(!kit.capturing.includes(true), "the poster capture is never published as capturing");
    // The redaction ran: masks installed, collected, verified and undone around the pixels.
    assert.ok(kit.guest.cdp.helperCalls.some((call) => call.method === "verify"));
    assert.equal(kit.guest.cdp.helperCalls.at(-1)?.method, "cleanup");
    assert.equal(await kit.manager.finishIdleTabClose("tab_1", id, 1), true);
  });

  it("keeps a frame narrower than 1280 px at its own width", async () => {
    const kit = await setup({ capture: { width: 900, height: 700 } });
    const id = await kit.begin();
    const poster = await kit.manager.captureIdleTabPoster("tab_1", id, 1);
    assert.deepEqual(poster && { width: poster.width, height: poster.height }, { width: 900, height: 700 });
    await kit.done();
  });

  it("steps down to a narrower poster when the wider JPEGs do not fit the byte cap", async () => {
    const encoded: number[] = [];
    const jpegBytes = (width: number) => {
      encoded.push(width);
      return width > 640 ? IDLE_POSTER_MAX_BYTES + 1 : 2048;
    };
    const kit = await setup({ capture: { width: 1800, height: 1000, jpegBytes } });
    const id = await kit.begin();
    const poster = await kit.manager.captureIdleTabPoster("tab_1", id, 1);
    assert.deepEqual(poster && { width: poster.width, height: poster.height }, { width: 640, height: 356 });
    assert.equal(Buffer.from(poster!.dataUrl.split(",")[1]!, "base64").byteLength, 2048);
    assert.deepEqual(encoded, [1280, 960, 640], "one encode per rung, widest first");
    await kit.done();
  });

  it("gives no poster when even the narrowest JPEG is over the byte cap", async () => {
    const kit = await setup({ capture: { width: 1800, height: 1000, jpegBytes: () => IDLE_POSTER_MAX_BYTES + 1 } });
    const id = await kit.begin();
    assert.equal(await kit.manager.captureIdleTabPoster("tab_1", id, 1), null);
    assert.ok(kit.logs.some((line) => line.includes("reason=sensitive-or-unencodable")));
    assert.equal(await kit.manager.finishIdleTabClose("tab_1", id, 1), true);
  });

  it("keeps the first rung that fits, a JPEG of exactly the cap included", async () => {
    const cases = [
      // 1280 over the cap, 960 exactly at it: 960 is kept.
      { capture: { width: 1800, height: 1000 }, bytes: (w: number) => (w > 960 ? IDLE_POSTER_MAX_BYTES + 1 : IDLE_POSTER_MAX_BYTES), size: { width: 960, height: 533 }, encoded: [1280, 960] },
      // A 1100 px frame starts at its own width, then steps to 960.
      { capture: { width: 1100, height: 900 }, bytes: (w: number) => (w > 960 ? IDLE_POSTER_MAX_BYTES + 1 : 4096), size: { width: 960, height: 785 }, encoded: [1100, 960] },
    ];
    for (const testCase of cases) {
      const encoded: number[] = [];
      const jpegBytes = (width: number) => { encoded.push(width); return testCase.bytes(width); };
      const kit = await setup({ capture: { ...testCase.capture, jpegBytes } });
      const id = await kit.begin();
      const poster = await kit.manager.captureIdleTabPoster("tab_1", id, 1);
      assert.deepEqual(poster && { width: poster.width, height: poster.height }, testCase.size);
      assert.deepEqual(encoded, testCase.encoded);
      await kit.done();
    }
  });

  it("bounds a tall frame by height as well, so its decoded poster stays small", async () => {
    // A 1400 x 4000 frame (tall narrow panel at 2x) fits the 1280 x 1600 box at 560 x 1600.
    const kit = await setup({ capture: { width: 1400, height: 4000 } });
    const id = await kit.begin();
    const poster = await kit.manager.captureIdleTabPoster("tab_1", id, 1);
    assert.deepEqual(poster && { width: poster.width, height: poster.height }, { width: 560, height: 1600 });
    await kit.done();
  });

  it("skips the poster of a page with a password field (fail closed, no masked poster)", async () => {
    let encodes = 0;
    const kit = await setup({
      frames: [{ ...TOP_FRAME, fields: [{ type: "password", value: "" }, { value: "user@example.com" }] }],
      capture: { width: 1800, height: 1000, jpegBytes: () => { encodes++; return 1024; } },
    });
    const id = await kit.begin();
    assert.equal(await kit.manager.captureIdleTabPoster("tab_1", id, 1), null);
    assert.equal(encodes, 0, "a sensitive frame is never encoded at any size");
    assert.ok(kit.logs.some((line) => line.includes("Preview idle poster skipped") && line.includes("sensitive")));
    // The hibernation itself still goes on.
    assert.equal(await kit.manager.finishIdleTabClose("tab_1", id, 1), true);
  });

  it("skips a page showing a secret token in its text", async () => {
    const kit = await setup({ frames: [{ ...TOP_FRAME, texts: ["Authorization: Bearer abcdefghijkl0123"] }] });
    const id = await kit.begin();
    assert.equal(await kit.manager.captureIdleTabPoster("tab_1", id, 1), null);
    await kit.done();
  });

  it("skips a sign-in or payment host and a non-web page before any pixel is taken", async () => {
    for (const url of ["https://accounts.google.com/signin", "https://checkout.stripe.com/pay", "file:///etc/hosts"]) {
      const kit = await setup({ url });
      const id = await kit.begin();
      assert.equal(await kit.manager.captureIdleTabPoster("tab_1", id, 1), null, url);
      assert.equal(kit.guest.wc.capturePage.mock.callCount(), 0, url);
      assert.ok(!kit.guest.cdp.helperCalls.some((call) => call.method === "collect"), url);
      await kit.done();
    }
  });

  it("takes nothing outside a begun, matching idle close", async () => {
    const kit = await setup();
    assert.equal(await kit.manager.captureIdleTabPoster("tab_1", "1", 1), null, "no reservation");
    const id = await kit.manager.reserveIdleTabClose("tab_1", kit.guest.wc.id, 1);
    assert.ok(id);
    try {
    assert.equal(await kit.manager.captureIdleTabPoster("tab_1", id, 1), null, "reserved but not begun");
    assert.equal(await kit.manager.beginIdleTabCleanup("tab_1", id, 1), true);
    assert.equal(await kit.manager.captureIdleTabPoster("tab_1", id, 2), null, "other version");
    await kit.manager.requestIdleTabCloseCancel("tab_1", id, 1);
    assert.equal(await kit.manager.captureIdleTabPoster("tab_1", id, 1), null, "cancel requested");
    assert.equal(kit.guest.wc.capturePage.mock.callCount(), 0);
    } finally {
      await kit.manager.cancelIdleTabClose("tab_1", id, 1);
    }
  });

  it("still refuses an ordinary screenshot of a tab inside its idle close", async () => {
    const kit = await setup();
    await kit.begin();
    await assert.rejects(kit.manager.captureScreenshot("tab_1"), (error: unknown) => (error as { _tag?: string })._tag === "PreviewTabNotFoundError");
    await kit.done();
  });

  it("takes nothing from a tab under a secret fence (an agent filled a secret there)", async () => {
    const kit = await setup();
    const id = await kit.begin();
    const automation = kit.manager.automation as { posterSecretGuard: (tabId: string) => { fenced: boolean; filledSecrets: ReadonlyArray<string> } };
    automation.posterSecretGuard = () => ({ fenced: true, filledSecrets: [] });
    assert.equal(await kit.manager.captureIdleTabPoster("tab_1", id, 1), null);
    assert.equal(kit.guest.wc.capturePage.mock.callCount(), 0);
    assert.ok(kit.logs.some((line) => line.includes("reason=secret-fence")));
    await kit.done();
  });

  it("skips a page echoing a secret an agent filled in any thread, which the static ruleset does not catch", async () => {
    const kit = await setup({ frames: [{ ...TOP_FRAME, fields: [{ value: "note: my-thread-secret-9988" }], texts: ["Hello"] }] });
    const id = await kit.begin();
    const automation = kit.manager.automation as { posterSecretGuard: (tabId: string) => { fenced: boolean; filledSecrets: ReadonlyArray<string> } };
    automation.posterSecretGuard = () => ({ fenced: false, filledSecrets: ["my-thread-secret-9988"] });
    assert.equal(await kit.manager.captureIdleTabPoster("tab_1", id, 1), null);
    // Without the filled secret the same page would give a poster: the match is what skipped it.
    automation.posterSecretGuard = () => ({ fenced: false, filledSecrets: [] });
    assert.ok(await kit.manager.captureIdleTabPoster("tab_1", id, 1));
    await kit.done();
  });
});
