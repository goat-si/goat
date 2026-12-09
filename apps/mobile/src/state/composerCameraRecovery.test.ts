import { beforeEach, expect, it, vi } from "vite-plus/test";

const native = vi.hoisted(() => ({
  take: vi.fn(),
  append: vi.fn(),
  ensure: vi.fn(),
  wait: vi.fn(async () => {}),
}));
vi.mock("../lib/composerImages", () => ({ takePendingComposerCameraPhoto: native.take }));
vi.mock("./use-composer-drafts", () => ({
  appendComposerDraftAttachments: native.append,
  ensureComposerDraftsLoaded: native.ensure,
  waitForComposerDraftsLoaded: native.wait,
}));

import { recoverPendingComposerCameraPhoto } from "./composerCameraRecovery";

const photo = { id: "shot", type: "image", name: "IMG_1.JPG" };

beforeEach(() => {
  native.take.mockReset();
  native.append.mockReset();
  native.ensure.mockReset();
  native.wait.mockClear();
});

it("adds a shot Android finished after killing the app to the thread draft that opened the camera", async () => {
  native.take.mockResolvedValue({
    target: { draftKey: "thread-draft", appendReference: true },
    attachments: [photo],
    error: null,
  });

  await recoverPendingComposerCameraPhoto();

  // Drafts load from disk first, so the shot joins the saved draft instead of replacing it.
  expect(native.ensure).toHaveBeenCalledTimes(1);
  expect(native.wait).toHaveBeenCalledTimes(1);
  expect(native.append).toHaveBeenCalledWith("thread-draft", [photo], { appendReference: true });
});

it("adds nothing when no camera was open or the shot could not be read", async () => {
  native.take.mockResolvedValueOnce(null);
  await recoverPendingComposerCameraPhoto();
  native.take.mockResolvedValueOnce({
    target: { draftKey: "thread-draft", appendReference: true },
    attachments: [],
    error: "Failed to read 'IMG_1.JPG'.",
  });
  await recoverPendingComposerCameraPhoto();
  expect(native.append).not.toHaveBeenCalled();
});

it("never lets a failed recovery stop the app from starting", async () => {
  native.take.mockRejectedValue(new Error("native module missing"));
  await expect(recoverPendingComposerCameraPhoto()).resolves.toBeUndefined();
});

