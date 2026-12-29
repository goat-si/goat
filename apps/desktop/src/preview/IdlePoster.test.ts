// GOAT 2 P4-E: the hibernation poster of a tab inside its begun idle close. Taken with the screenshot redaction
// pipeline, quietly (never published as `capturing`, which would make the renderer protect the tab it is putting to
// sleep), and skipped (null) for any page where the shared secret ruleset hid something: fail closed.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createPreviewManager } from "./Manager.ts";
import type { PreviewPort } from "./previewPort.ts";
import { makeArtifactPort, makeCaptureGuest, makeFakeCdp, TOP_FRAME } from "../test-fixtures/captureTestkit.ts";
import { flush } from "../test-fixtures/previewTestkit.ts";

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
    // discipline-allow: test-fixed-sleep the port's timer, passed through as Screencast.test.ts does
    setTimeout: (callback, delayMs) => setTimeout(callback, delayMs),
    clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
    log: (line) => logs.push(line),
  };
  const manager = createPreviewManager(port, { artifacts: makeArtifactPort() });
  await manager.createTab("tab_1");
  await manager.registerWebview("tab_1", guest.wc.id);
  await flush();
  const reserved: string[] = [];
  const begin = async () => {
    const id = await manager.reserveIdleTabClose("tab_1", guest.wc.id, 1);
    assert.ok(id);
    reserved.push(id);
    assert.equal(await manager.beginIdleTabCleanup("tab_1", id, 1), true);
    return id;
  };
  const done = async () => { for (const id of reserved) await manager.cancelIdleTabClose("tab_1", id, 1); };
  return { manager, guest, logs, begin, done };
};

describe("hibernation poster privacy fail-closed", () => {
  it("skips pages with password fields, secret tokens, or sensitive/non-web hosts without encoding pixels", async () => {
    let encodes = 0;
    const pwKit = await setup({
      frames: [{ ...TOP_FRAME, fields: [{ type: "password", value: "" }] }],
      capture: { width: 1280, height: 800, jpegBytes: () => { encodes++; return 1024; } },
    });
    const pwId = await pwKit.begin();
    assert.equal(await pwKit.manager.captureIdleTabPoster("tab_1", pwId, 1), null);
    assert.equal(encodes, 0);
    assert.equal(await pwKit.manager.finishIdleTabClose("tab_1", pwId, 1), true);

    const tokKit = await setup({ frames: [{ ...TOP_FRAME, texts: ["Authorization: Bearer abcdefghijkl0123"] }] });
    assert.equal(await tokKit.manager.captureIdleTabPoster("tab_1", await tokKit.begin(), 1), null);
    await tokKit.done();

    for (const url of ["https://accounts.google.com/signin", "https://checkout.stripe.com/pay", "file:///etc/hosts"]) {
      const kit = await setup({ url });
      assert.equal(await kit.manager.captureIdleTabPoster("tab_1", await kit.begin(), 1), null, url);
      assert.equal(kit.guest.wc.capturePage.mock.callCount(), 0, url);
      await kit.done();
    }
  });

  it("skips secret-fenced tabs and pages echoing cross-thread filled secrets", async () => {
    const fencedKit = await setup();
    const fencedId = await fencedKit.begin();
    const automation = fencedKit.manager.automation as { posterSecretGuard: (tabId: string) => { fenced: boolean; filledSecrets: ReadonlyArray<string> } };
    automation.posterSecretGuard = () => ({ fenced: true, filledSecrets: [] });
    assert.equal(await fencedKit.manager.captureIdleTabPoster("tab_1", fencedId, 1), null);
    assert.equal(fencedKit.guest.wc.capturePage.mock.callCount(), 0);
    await fencedKit.done();

    const echoKit = await setup({ frames: [{ ...TOP_FRAME, fields: [{ value: "note: my-thread-secret-9988" }], texts: ["Hello"] }] });
    const echoId = await echoKit.begin();
    const echoAuto = echoKit.manager.automation as { posterSecretGuard: (tabId: string) => { fenced: boolean; filledSecrets: ReadonlyArray<string> } };
    echoAuto.posterSecretGuard = () => ({ fenced: false, filledSecrets: ["my-thread-secret-9988"] });
    assert.equal(await echoKit.manager.captureIdleTabPoster("tab_1", echoId, 1), null);
    echoAuto.posterSecretGuard = () => ({ fenced: false, filledSecrets: [] });
    assert.ok(await echoKit.manager.captureIdleTabPoster("tab_1", echoId, 1));
    await echoKit.done();
  });
});
