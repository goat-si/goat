import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import type { ServerConfig } from "@goat2/contracts";

import type { DraftComposerAttachment } from "../lib/composerImages";

const native = vi.hoisted(() => ({
  capture: vi.fn(),
  alert: vi.fn(),
  openSettings: vi.fn(async () => {}),
  append: vi.fn((..._args: unknown[]) => 0),
  remove: vi.fn(async (_uri: string) => {}),
}));
vi.mock("react-native", () => ({ Linking: { openSettings: native.openSettings } }));
vi.mock("../components/ui/Dialog", () => ({ alert: native.alert }));
vi.mock("../lib/composerImages", () => ({
  captureComposerPhoto: native.capture,
  pickComposerMedia: vi.fn(),
  pickComposerFiles: vi.fn(),
  convertPastedImagesToAttachments: vi.fn(),
  createPastedTextComposerAttachment: vi.fn(),
  removePersistedComposerAttachmentFile: native.remove,
}));
vi.mock("./use-composer-drafts", () => ({
  appendComposerDraftAttachments: native.append,
  captureComposerDraftInsertion: () => ({ text: "", start: 0, end: 0 }),
  countComposerDraftAttachmentsAfterSelection: () => 2,
  getComposerDraftSnapshot: () => ({ attachments: [] }),
}));

import { useComposerAttachmentActions } from "./use-composer-attachment-actions";
import { abortComposerDraftOperations } from "./composerDraftOperations";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const photo = {
  id: "shot",
  type: "image",
  name: "IMG_1.JPG",
  mimeType: "image/jpeg",
  sizeBytes: 4,
  dataUrl: "data:image/jpeg;base64,/9j/2Q==",
  previewUri: "file:///cache/rendered.jpg",
} as DraftComposerAttachment;

async function mount(props: { draftKey: string | null; locked?: boolean }) {
  native.capture.mockReset();
  native.alert.mockReset();
  native.openSettings.mockClear();
  native.append.mockClear();
  let actions: ReturnType<typeof useComposerAttachmentActions> | null = null;
  function Probe() {
    actions = useComposerAttachmentActions({
      draftKey: props.draftKey,
      serverConfig: null as ServerConfig | null,
      ...(props.locked === undefined ? {} : { locked: props.locked }),
    });
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Probe />));
  return {
    take: () => act(async () => actions?.onCaptureDraftPhoto()),
    unmount: () => act(async () => root.unmount()),
  };
}

it("a photo taken from the thread composer joins the draft where the cursor is", async () => {
  const view = await mount({ draftKey: "draft-1" });
  native.capture.mockResolvedValue({ attachments: [photo], error: null, refusal: null });
  await view.take();
  // The draft goes with the capture, so a shot Android recovers after killing the app finds it.
  expect(native.capture).toHaveBeenCalledWith({
    existingCount: 2,
    target: { draftKey: "draft-1", appendReference: true },
  });
  expect(native.append).toHaveBeenCalledWith("draft-1", [photo], {
    appendReference: true,
    insertion: { text: "", start: 0, end: 0 },
  });
  expect(native.alert).not.toHaveBeenCalled();
  await view.unmount();
});

it("denied camera access in the thread composer offers Open Settings", async () => {
  const view = await mount({ draftKey: "draft-1" });
  native.capture.mockResolvedValue({ attachments: [], error: null, refusal: "permission-denied" });
  await view.take();
  expect(native.append.mock.calls.flatMap(([, items]) => items as unknown[])).toEqual([]);
  const [title, , buttons] = native.alert.mock.calls[0] as [
    string,
    string,
    Array<{ text: string; onPress?: () => void }>,
  ];
  expect(title).toBe("Camera access needed");
  buttons.find((button) => button.text === "Open Settings")?.onPress?.();
  expect(native.openSettings).toHaveBeenCalledTimes(1);
  await view.unmount();
});

it("a camera the thread composer cannot open is explained", async () => {
  const view = await mount({ draftKey: "draft-1" });
  native.capture.mockResolvedValue({ attachments: [], error: null, refusal: "camera-unavailable" });
  await view.take();
  expect(native.alert).toHaveBeenCalledWith(
    "Camera unavailable",
    "This device has no camera to take a photo with. Choose one from your Photo Library instead.",
  );
  await view.unmount();
});

it("a cancelled capture leaves the draft and says nothing", async () => {
  const view = await mount({ draftKey: "draft-1" });
  native.capture.mockResolvedValue({ attachments: [], error: null, refusal: null });
  await view.take();
  expect(native.append).toHaveBeenCalledWith("draft-1", [], expect.anything());
  expect(native.alert).not.toHaveBeenCalled();
  await view.unmount();
});

it("a locked composer never opens the camera", async () => {
  const view = await mount({ draftKey: "draft-1", locked: true });
  await view.take();
  expect(native.capture).not.toHaveBeenCalled();
  await view.unmount();
});

it("a camera or draft failure is shown as an alert and never escapes Take Photo", async () => {
  const view = await mount({ draftKey: "draft-1" });
  native.capture.mockRejectedValueOnce(new Error("The camera stopped."));
  await expect(view.take()).resolves.toBeUndefined();
  expect(native.alert).toHaveBeenLastCalledWith("Could not take photo", "The camera stopped.");

  native.capture.mockResolvedValueOnce({ attachments: [photo], error: null, refusal: null });
  native.append.mockImplementationOnce(() => {
    throw new Error("The draft could not be saved.");
  });
  await expect(view.take()).resolves.toBeUndefined();
  expect(native.alert).toHaveBeenLastCalledWith("Could not take photo", "The draft could not be saved.");
  await view.unmount();
});

it("a draft discarded while the camera was open takes nothing and shows no alert", async () => {
  const view = await mount({ draftKey: "draft-1" });
  let answer: (value: unknown) => void = () => {};
  native.capture.mockReturnValue(new Promise((resolve) => (answer = resolve)));
  const taking = view.take();
  abortComposerDraftOperations("draft-1");
  answer({
    attachments: [],
    error: "'IMG_1.JPG' exceeds the 10 MB attachment limit.",
    refusal: "permission-denied",
  });
  await taking;
  expect(native.alert).not.toHaveBeenCalled();
  expect(native.append).not.toHaveBeenCalled();
  await view.unmount();
});

