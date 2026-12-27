// @vitest-environment jsdom
// The image compressor is its own chunk: an image whose compressor did not load can be tried again in place.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { copyDraftEntries } from "./composerDraftIdb.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const state = vi.hoisted(() => ({
  client: { uploadHttpBase: "http://127.0.0.1:4100", subscribe: () => () => {}, getSnapshot: () => ({ connection: "open" }) },
  load: vi.fn(),
}));
vi.mock("./host/HostProvider.tsx", () => ({ useClient: () => state.client, useHostSelector: <T,>(select: (snapshot: { connection: string }) => T) => select({ connection: "open" }) }));
vi.mock("./timeline/hostItems", async (importOriginal) => ({ ...(await importOriginal<object>()), installTimelineHost: () => () => {} }));
vi.mock("./state/attachments", () => ({ attachmentUploadAvailable: () => true, subscribeAttachmentUploadAvailability: () => () => {} }));
vi.mock("./deferredImageCompression.ts", () => ({ imageCompression: { load: state.load } }));
URL.createObjectURL = () => "blob:image";
URL.revokeObjectURL = () => {};

const { useComposerAttachmentUploads } = await import("./useComposerAttachmentUploads.ts");

it("offers Try again for an image whose compressor did not load, and prepares it then", async () => {
  let uploads!: ReturnType<typeof useComposerAttachmentUploads>;
  const Probe = () => { uploads = useComposerAttachmentUploads({ threadId: "thread-1" }); return null; };
  const prepareImageForAttachment = vi.fn(async (file: File) => ({ ok: true, file, recompressed: false }));
  state.load.mockRejectedValueOnce(new Error("offline")).mockResolvedValue({ prepareImageForAttachment });
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(createElement(Probe)));
  await act(async () => uploads.add([new File(["x"], "shot.png", { type: "image/png" })]));
  expect(uploads.items[0]).toMatchObject({ status: "failed", retryable: true, reason: "This view could not be loaded. Reload to try again." });
  await act(async () => uploads.retry(uploads.items[0]!.id));
  expect(prepareImageForAttachment).toHaveBeenCalledTimes(1);
  expect(uploads.items[0]!.reason).not.toBe("This view could not be loaded. Reload to try again.");
  await act(async () => root.unmount());
});

it("keeps the retry when the draft is stored and read back", () => {
  const file = new File(["x"], "shot.png", { type: "image/png" });
  const attachment = { type: "image" as const, id: "a", name: file.name, mimeType: file.type, sizeBytes: file.size, previewUrl: "blob:image", file };
  expect(copyDraftEntries([{ attachment, error: "not loaded", compressorMissing: true }])[0]).toMatchObject({ error: "not loaded", compressorMissing: true });
});
