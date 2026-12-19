import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import {
  PROVIDER_SEND_TURN_MAX_ATTACHMENTS,
  PROVIDER_SEND_TURN_MAX_IMAGE_BYTES,
} from "@goat2/contracts";
import type { ImagePickerAsset } from "expo-image-picker";

const mocks = vi.hoisted(() => ({
  documentUri: "file:///documents",
  pickFile: vi.fn(),
  pickMedia: vi.fn(),
  requestCamera: vi.fn(),
  launchCamera: vi.fn(),
  pendingResult: vi.fn(),
  platform: { OS: "ios" },
  appStateListeners: new Set<(state: string) => void>(),
  written: new Map<string, string>(),
  iosCapture: vi.fn(),
  copy: vi.fn(),
  delete: vi.fn(),
  open: vi.fn(),
  size: vi.fn(),
  exists: vi.fn(),
  readBase64: vi.fn(),
  manipulate: vi.fn(),
  release: vi.fn(),
}));

vi.mock("expo-file-system", () => {
  class Directory {
    readonly uri: string;

    constructor(root: string | { readonly uri: string }, name: string) {
      this.uri = `${typeof root === "string" ? root : root.uri}/${name}`;
    }

    create(): void {}
  }

  class File {
    readonly uri: string;

    constructor(source: string | { readonly uri: string }, name?: string) {
      this.uri = typeof source === "string" ? source : `${source.uri}/${name}`;
    }

    get exists(): boolean {
      const override = mocks.exists(this.uri);
      if (typeof override === "boolean") return override;
      // Picked and copied files are there; the camera's draft note is there only once written.
      return !this.uri.endsWith("/composer-camera-pending.json") || mocks.written.has(this.uri);
    }

    get size(): number | null {
      return mocks.size(this.uri) ?? null;
    }

    get name(): string {
      return this.uri.split("/").at(-1) ?? "";
    }

    get type(): string {
      return "video/quicktime";
    }

    create(): void {}

    open(mode: string) {
      return mocks.open(this.uri, mode);
    }

    async copy(destination: File): Promise<void> {
      await mocks.copy(this.uri, destination.uri);
    }

    async base64(): Promise<string> {
      return mocks.readBase64(this.uri);
    }

    write(content: string): void {
      mocks.written.set(this.uri, content);
    }

    async text(): Promise<string> {
      const content = mocks.written.get(this.uri);
      if (content === undefined) throw new Error("missing file");
      return content;
    }

    delete(): void {
      mocks.delete(this.uri);
      mocks.written.delete(this.uri);
    }
  }

  return {
    Directory,
    File,
    FileMode: { ReadOnly: "r", WriteOnly: "w" },
    Paths: {
      get document() {
        return { uri: mocks.documentUri };
      },
    },
  };
});

vi.mock("expo-image-picker", () => ({
  launchImageLibraryAsync: mocks.pickMedia,
  requestCameraPermissionsAsync: mocks.requestCamera,
  launchCameraAsync: mocks.launchCamera,
  getPendingResultAsync: mocks.pendingResult,
}));
vi.mock("../native/GoatCameraCapture", () => ({ captureIosCameraPhoto: mocks.iosCapture }));
vi.mock("react-native", () => ({
  Platform: mocks.platform,
  AppState: {
    addEventListener: (_event: string, listener: (state: string) => void) => {
      mocks.appStateListeners.add(listener);
      return { remove: () => mocks.appStateListeners.delete(listener) };
    },
  },
}));
vi.mock("expo-document-picker", () => ({ getDocumentAsync: mocks.pickFile }));
vi.mock("expo-image-manipulator", () => ({
  SaveFormat: { JPEG: "jpeg", PNG: "png", WEBP: "webp" },
  ImageManipulator: { manipulate: mocks.manipulate },
}));
vi.mock("./uuid", () => ({ uuidv4: () => "attachment-id" }));

import {
  captureComposerPhoto,
  persistComposerAttachmentFile,
  isComposerImageAttachment,
  pickComposerFiles,
  pickComposerImages,
  pickComposerMedia,
  removePersistedComposerAttachmentFile,
  takePendingComposerCameraPhoto,
} from "./composerImages";
import { isForegroundHandoffActive } from "./foreground-handoff";
import { retainComposerAttachmentFile } from "./composerAttachmentFiles";

describe("composer file attachments", () => {
  beforeEach(() => {
    mocks.documentUri = "file:///documents";
    mocks.pickFile.mockReset();
    mocks.pickMedia.mockReset();
    mocks.copy.mockReset();
    mocks.delete.mockReset();
    mocks.open.mockReset();
    mocks.size.mockReset();
    mocks.exists.mockReset();
    mocks.readBase64.mockReset();
    mocks.manipulate.mockReset();
    mocks.size.mockImplementation((uri: string) => (uri.startsWith("content:") ? null : 42));
  });

  describe("photo library image conversion", () => {
    const rendered = { uri: "file:///cache/ImageManipulator/photo.jpg", sizeBytes: 4 };
    const photo: ImagePickerAsset = {
      uri: "file:///picker/photo.heic",
      type: "image",
      fileName: "photo.HEIC",
      mimeType: "image/heic",
      fileSize: 4 * 1024 * 1024,
      width: 4032,
      height: 3024,
    };
    type Size = { width: number; height: number };
    const native = {
      size: { width: 1, height: 1 } as Size,
      resizes: [] as Size[],
      saved: rendered as { uri: string; sizeBytes?: number },
      encode: null as ((size: Size, format: string) => { uri: string; sizeBytes: number }) | null,
      renderedSizes: new Map<string, number>(),
    };

    beforeEach(() => {
      native.size = { width: 1, height: 1 };
      native.resizes = [];
      native.saved = rendered;
      native.encode = null;
      native.renderedSizes.clear();
      mocks.size.mockImplementation((uri: string) => {
        if (native.renderedSizes.has(uri)) return native.renderedSizes.get(uri)!;
        return uri.startsWith("content:") ? null : 42;
      });
      mocks.manipulate.mockReset();
      mocks.release.mockReset();
      mocks.manipulate.mockImplementation((source: string | Size) => {
        let size = typeof source === "string" ? native.size : source;
        const context = {
          resize(next: Size) {
            native.resizes.push(next);
            size = next;
            return context;
          },
          renderAsync: async () => ({
            width: size.width,
            height: size.height,
            release: mocks.release,
            saveAsync: async (options: { format: string }) => {
              const out = native.encode?.(size, options.format) ?? native.saved;
              if (out.sizeBytes !== undefined) native.renderedSizes.set(out.uri, out.sizeBytes);
              return { uri: out.uri };
            },
          }),
        };
        return context;
      });
    });

    it.each(["image/heic", "image/heif", undefined])(
      "renders a %s photo to JPEG natively and previews the rendered file",
      async (mimeType) => {
        mocks.pickMedia.mockResolvedValue({
          canceled: false,
          assets: [{ ...photo, mimeType }],
        });

        const result = await pickComposerImages({ existingCount: 0 });

        expect(mocks.pickMedia).toHaveBeenCalledWith(expect.objectContaining({ base64: false }));
        expect(mocks.manipulate).toHaveBeenCalledWith(photo.uri);
        expect(mocks.readBase64).not.toHaveBeenCalled();
        expect(result).toEqual({
          images: [
            {
              id: "attachment-id",
              type: "image",
              name: "photo.jpg",
              mimeType: "image/jpeg",
              sizeBytes: 4,
              fileUri: rendered.uri,
              previewUri: rendered.uri,
            },
          ],
          error: null,
        });
      },
    );

    it.each([
      { extension: "png", mimeType: "image/png", bytes: Buffer.from("iVBORw0KGgo=", "base64") },
      { extension: "gif", mimeType: "image/gif", bytes: Buffer.from("R0lGODlh", "base64") },
      { extension: "webp", mimeType: "image/webp", bytes: Buffer.from("UklGRgQAAABXRUJQ", "base64") },
    ])("keeps original $extension file without calling File.base64()", async (original) => {
      const name = `photo.${original.extension}`;
      mocks.pickMedia.mockResolvedValue({
        canceled: false,
        assets: [{ ...photo, fileName: name, mimeType: original.mimeType }],
      });
      mocks.size.mockImplementation((uri: string) =>
        uri === photo.uri ? original.bytes.byteLength : 42,
      );
      mocks.open.mockReturnValue({
        readBytes: vi.fn().mockResolvedValueOnce(new Uint8Array(original.bytes)).mockResolvedValue(new Uint8Array()),
        close: vi.fn(),
      });

      const result = await pickComposerImages({ existingCount: 0 });

      expect(mocks.manipulate).not.toHaveBeenCalled();
      expect(mocks.readBase64).not.toHaveBeenCalled();
      expect(result.error).toBeNull();
      expect(result.images).toEqual([
        expect.objectContaining({
          name,
          mimeType: original.mimeType,
          sizeBytes: original.bytes.byteLength,
          fileUri: photo.uri,
          previewUri: photo.uri,
        }),
      ]);
      expect(result.images[0]?.dataUrl).toBeUndefined();
    });

    it("shrinks a fitted PNG further when re-encoding it exceeds the image limit", async () => {
      const header = Buffer.alloc(24);
      Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(header);
      header.write("IHDR", 12);
      header.writeUInt32BE(1668, 16);
      header.writeUInt32BE(2388, 20);
      native.size = { width: 1668, height: 2388 };
      // Native PNG encoding of the 2000px resample is larger than the 7 MB original.
      native.encode = (size, format) => ({
        uri: `file:///cache/fitted-${size.width}x${size.height}.${format}`,
        sizeBytes: size.width * size.height * 4,
      });
      mocks.size.mockImplementation((uri: string) =>
        native.renderedSizes.get(uri) ?? 7 * 1024 * 1024,
      );
      mocks.open.mockReturnValue({
        readBytes: vi.fn().mockResolvedValueOnce(new Uint8Array(header)).mockResolvedValue(new Uint8Array()),
        close: vi.fn(),
      });
      mocks.pickMedia.mockResolvedValue({
        canceled: false,
        assets: [{ ...photo, fileName: "IMG_9280.png", mimeType: "image/png" }],
      });

      const result = await pickComposerImages({ existingCount: 0 });

      expect(result.error).toBeNull();
      const [image] = result.images;
      const last = native.resizes.at(-1)!;
      expect(native.resizes[0]).toEqual({ width: 1397, height: 2000 });
      expect(Math.max(last.width, last.height)).toBeLessThan(2000);
      expect(image).toEqual(
        expect.objectContaining({
          name: "IMG_9280.png",
          mimeType: "image/png",
          sizeBytes: last.width * last.height * 4,
          fileUri: `file:///cache/fitted-${last.width}x${last.height}.png`,
          previewUri: `file:///cache/fitted-${last.width}x${last.height}.png`,
        }),
      );
      expect(image!.sizeBytes).toBeLessThanOrEqual(PROVIDER_SEND_TURN_MAX_IMAGE_BYTES);
      expect(mocks.delete).toHaveBeenCalledWith("file:///cache/fitted-1397x2000.png");
      expect(mocks.delete).not.toHaveBeenCalledWith(image!.previewUri);
      expect(mocks.readBase64).not.toHaveBeenCalled();
    });

    it("measures the picker file instead of trusting the reported size", async () => {
      mocks.pickMedia.mockResolvedValue({
        canceled: false,
        assets: [{ ...photo, fileName: "photo.png", mimeType: "image/png", fileSize: 42 }],
      });
      mocks.size.mockImplementation((uri: string) =>
        native.renderedSizes.get(uri) ?? PROVIDER_SEND_TURN_MAX_IMAGE_BYTES + 1,
      );

      const result = await pickComposerImages({ existingCount: 0 });

      expect(mocks.readBase64).not.toHaveBeenCalled();
      expect(mocks.manipulate).toHaveBeenCalledWith(photo.uri);
      expect(result.images).toEqual([expect.objectContaining({ mimeType: "image/jpeg" })]);
    });

    // regression: #11440 render photo library picks to a bounded JPEG off the JS thread
    it("renders a supported original whose size cannot be measured", async () => {
      mocks.pickMedia.mockResolvedValue({
        canceled: false,
        assets: [
          { ...photo, uri: "content://media/1", fileName: "photo.png", mimeType: "image/png" },
        ],
      });

      const result = await pickComposerImages({ existingCount: 0 });

      expect(mocks.readBase64).not.toHaveBeenCalled();
      expect(mocks.manipulate).toHaveBeenCalledWith("content://media/1");
      expect(result.images).toEqual([expect.objectContaining({ mimeType: "image/jpeg" })]);
    });

    it("checks the rendered JPEG against the image limit", async () => {
      native.saved = {
        uri: rendered.uri,
        sizeBytes: PROVIDER_SEND_TURN_MAX_IMAGE_BYTES + 1,
      };
      mocks.pickMedia.mockResolvedValue({ canceled: false, assets: [photo] });

      await expect(pickComposerImages({ existingCount: 0 })).resolves.toEqual({
        images: [],
        error: "'photo.HEIC' exceeds the 10 MB attachment limit.",
      });
    });

    it("retains a rendered photo when another original cannot be read", async () => {
      const missingUri = "file:///picker/missing.gif";
      mocks.pickMedia.mockResolvedValue({
        canceled: false,
        assets: [{ ...photo, uri: missingUri, fileName: "missing.gif", mimeType: "image/gif" }, photo],
      });
      mocks.exists.mockImplementation((uri: string) => (uri === missingUri ? false : undefined));

      const result = await pickComposerImages({ existingCount: 0 });

      expect(result.images).toEqual([expect.objectContaining({ name: "photo.jpg" })]);
      expect(result.error).toBe("Failed to read 'missing.gif'.");
    });

    // regression: #11440 render photo library picks to a bounded JPEG off the JS thread
    it("reports a photo the native renderer cannot decode", async () => {
      mocks.manipulate.mockImplementation(() => ({
        resize: () => {
          throw new Error("unreachable");
        },
        renderAsync: () => Promise.reject(new Error("corrupt")),
      }));
      mocks.pickMedia.mockResolvedValue({ canceled: false, assets: [photo] });

      await expect(pickComposerImages({ existingCount: 0 })).resolves.toEqual({
        images: [],
        error: "Failed to read 'photo.HEIC'.",
      });
    });

    describe("camera capture", () => {
      const capture: ImagePickerAsset = {
        uri: "file:///cache/ImagePicker/capture.jpg",
        type: "image",
        fileName: "IMG_0042.JPG",
        mimeType: "image/jpeg",
        fileSize: 3 * 1024 * 1024,
        width: 4032,
        height: 3024,
      };
      const marker = "file:///documents/composer-camera-pending.json";
      const target = { draftKey: "thread-draft", appendReference: true };
      const attached = {
        id: "attachment-id",
        type: "image",
        name: "IMG_0042.JPG",
        mimeType: "image/jpeg",
        sizeBytes: 4,
        fileUri: "file:///documents/t3-composer-attachments/attachment-id-IMG_0042.JPG",
        previewUri: "file:///documents/t3-composer-attachments/attachment-id-IMG_0042.JPG",
      };

      beforeEach(() => {
        mocks.requestCamera.mockReset();
        mocks.launchCamera.mockReset();
        mocks.pendingResult.mockReset();
        mocks.appStateListeners.clear();
        mocks.written.clear();
        mocks.iosCapture.mockReset();
        // expo-image-picker opens the camera on Android; iOS has its own presenter (below).
        mocks.platform.OS = "android";
        mocks.requestCamera.mockResolvedValue({ granted: true, status: "granted", canAskAgain: true });
        mocks.pendingResult.mockResolvedValue(null);
      });

      it("asks for the camera, renders the shot to an upright JPEG and deletes both files", async () => {
        let handoffDuringCapture = false;
        mocks.launchCamera.mockImplementation(async () => {
          handoffDuringCapture = isForegroundHandoffActive();
          return { canceled: false, assets: [capture] };
        });

        const result = await captureComposerPhoto({ existingCount: 0 });

        expect(mocks.requestCamera).toHaveBeenCalledTimes(1);
        expect(mocks.launchCamera).toHaveBeenCalledWith(
          expect.objectContaining({ mediaTypes: ["images"], base64: false, exif: false }),
        );
        expect(handoffDuringCapture).toBe(true);
        expect(isForegroundHandoffActive()).toBe(false);
        // Even an under-limit JPEG is re-rendered: the render applies EXIF orientation and drops
        // the capture's metadata, as HEIC library photos are.
        expect(mocks.manipulate).toHaveBeenCalledWith(capture.uri);
        expect(mocks.readBase64).not.toHaveBeenCalled();
        expect(mocks.delete).toHaveBeenCalledWith(capture.uri);
        expect(mocks.delete).toHaveBeenCalledWith(rendered.uri);
        expect(result).toEqual({ attachments: [attached], error: null, refusal: null });
      });

      it("refuses with the Settings recovery when camera access is denied for good", async () => {
        mocks.requestCamera.mockResolvedValue({ granted: false, status: "denied", canAskAgain: false });

        await expect(captureComposerPhoto({ existingCount: 0 })).resolves.toEqual({
          attachments: [],
          error: null,
          refusal: "permission-denied",
        });
        expect(mocks.launchCamera).not.toHaveBeenCalled();
      });

      it("tells a once-refused Android prompt apart, since the next tap asks again", async () => {
        mocks.requestCamera.mockResolvedValue({ granted: false, status: "denied", canAskAgain: true });

        await expect(captureComposerPhoto({ existingCount: 0 })).resolves.toEqual({
          attachments: [],
          error: null,
          refusal: "permission-dismissed",
        });
        expect(mocks.launchCamera).not.toHaveBeenCalled();
      });

      it.each(["ERR_USER_REJECTED_PERMISSIONS", "ERR_MISSING_CAMERA_PERMISSION"])(
        "treats a native %s from the launch as denied access",
        async (code) => {
          mocks.launchCamera.mockRejectedValue(Object.assign(new Error("rejected"), { code }));

          await expect(captureComposerPhoto({ existingCount: 0 })).resolves.toEqual({
            attachments: [],
            error: null,
            refusal: "permission-denied",
          });
        },
      );

      it("is a clean no-op when the person cancels the camera", async () => {
        mocks.launchCamera.mockResolvedValue({ canceled: true, assets: null });

        await expect(captureComposerPhoto({ existingCount: 0 })).resolves.toEqual({
          attachments: [],
          error: null,
          refusal: null,
        });
        expect(mocks.manipulate).not.toHaveBeenCalled();
        expect(mocks.delete).not.toHaveBeenCalledWith(capture.uri);
        expect(isForegroundHandoffActive()).toBe(false);
      });

      it("reports an Android device with no camera app as camera unavailable", async () => {
        mocks.launchCamera.mockRejectedValue(
          Object.assign(new Error("Failed to resolve activity to handle the intent"), {
            code: "ERR_MISSING_ACTIVITY_TO_HANDLE_INTENT",
          }),
        );

        await expect(captureComposerPhoto({ existingCount: 0 })).resolves.toEqual({
          attachments: [],
          error: null,
          refusal: "camera-unavailable",
        });
        expect(isForegroundHandoffActive()).toBe(false);
      });

      it("reports any other camera failure as an error", async () => {
        mocks.launchCamera.mockRejectedValue(new Error("Camera is in use"));

        await expect(captureComposerPhoto({ existingCount: 0 })).resolves.toEqual({
          attachments: [],
          error: "Camera is in use",
          refusal: null,
        });
      });

      it("does not open the camera when the message has no attachment slots left", async () => {
        await expect(
          captureComposerPhoto({ existingCount: PROVIDER_SEND_TURN_MAX_ATTACHMENTS }),
        ).resolves.toEqual({
          attachments: [],
          error: `You can attach up to ${PROVIDER_SEND_TURN_MAX_ATTACHMENTS} attachments per message.`,
          refusal: null,
        });
        expect(mocks.requestCamera).not.toHaveBeenCalled();
        expect(mocks.launchCamera).not.toHaveBeenCalled();
      });

      it("checks the rendered shot against the image limit and deletes the capture and render", async () => {
        native.saved = {
          uri: rendered.uri,
          sizeBytes: PROVIDER_SEND_TURN_MAX_IMAGE_BYTES + 1,
        };
        mocks.launchCamera.mockResolvedValue({ canceled: false, assets: [capture] });

        await expect(captureComposerPhoto({ existingCount: 0 })).resolves.toEqual({
          attachments: [],
          error: "'IMG_0042.JPG' exceeds the 10 MB attachment limit.",
          refusal: null,
        });
        expect(mocks.delete).toHaveBeenCalledWith(capture.uri);
        expect(mocks.delete).toHaveBeenCalledWith(rendered.uri);
      });

      it("reports a shot the renderer cannot decode and deletes the capture", async () => {
        mocks.manipulate.mockImplementation(() => ({
          resize: () => {
            throw new Error("unreachable");
          },
          renderAsync: () => Promise.reject(new Error("corrupt")),
        }));
        mocks.launchCamera.mockResolvedValue({ canceled: false, assets: [capture] });

        await expect(captureComposerPhoto({ existingCount: 0 })).resolves.toEqual({
          attachments: [],
          error: "Failed to read 'IMG_0042.JPG'.",
          refusal: null,
        });
        expect(mocks.delete).toHaveBeenCalledWith(capture.uri);
      });

      // The composer's + menu crashed the iOS app on Take Photo (TestFlight 29947809, 29950872); iOS now
      // opens the camera through GOAT's presenter, which answers every case with an outcome.
      describe("iOS", () => {
        beforeEach(() => {
          mocks.platform.OS = "ios";
        });

        it("opens GOAT's camera presenter, never expo-image-picker, and attaches the shot", async () => {
          let handoffDuringCapture = false;
          mocks.iosCapture.mockImplementation(async () => {
            handoffDuringCapture = isForegroundHandoffActive();
            return { status: "captured", uri: capture.uri, width: 4032, height: 3024 };
          });

          await expect(captureComposerPhoto({ existingCount: 0, target })).resolves.toEqual({
            attachments: [
              {
                ...attached,
                name: "photo.jpg",
                fileUri: "file:///documents/t3-composer-attachments/attachment-id-photo.jpg",
                previewUri: "file:///documents/t3-composer-attachments/attachment-id-photo.jpg",
              },
            ],
            error: null,
            refusal: null,
          });
          expect(mocks.requestCamera).not.toHaveBeenCalled();
          expect(mocks.launchCamera).not.toHaveBeenCalled();
          expect(handoffDuringCapture).toBe(true);
          expect(isForegroundHandoffActive()).toBe(false);
          // The same render as a library photo: upright, no metadata, and neither file kept.
          expect(mocks.manipulate).toHaveBeenCalledWith(capture.uri);
          expect(mocks.delete).toHaveBeenCalledWith(capture.uri);
          expect(mocks.delete).toHaveBeenCalledWith(rendered.uri);
          // Only Android needs the draft note for a process death.
          expect(mocks.written.has(marker)).toBe(false);
        });

        it.each([
          { status: "denied", refusal: "permission-denied" },
          { status: "unavailable", refusal: "camera-unavailable" },
          { status: "canceled", refusal: null },
          { status: "busy", refusal: null },
        ] as const)("a $status camera leaves the draft as it is", async ({ status, refusal }) => {
          mocks.iosCapture.mockResolvedValue({ status });

          await expect(captureComposerPhoto({ existingCount: 0 })).resolves.toEqual({
            attachments: [],
            error: null,
            refusal,
          });
          expect(mocks.manipulate).not.toHaveBeenCalled();
          expect(isForegroundHandoffActive()).toBe(false);
        });

        it("reports why the camera failed", async () => {
          mocks.iosCapture.mockResolvedValue({ status: "failed", message: "The photo could not be saved." });

          await expect(captureComposerPhoto({ existingCount: 0 })).resolves.toEqual({
            attachments: [],
            error: "The photo could not be saved.",
            refusal: null,
          });
        });

        it("never rejects, even when the presenter does", async () => {
          mocks.iosCapture.mockRejectedValue(new Error("The camera stopped."));

          await expect(captureComposerPhoto({ existingCount: 0 })).resolves.toEqual({
            attachments: [],
            error: "The camera stopped.",
            refusal: null,
          });
          expect(isForegroundHandoffActive()).toBe(false);
        });
      });

      describe("Android activity destruction", () => {
        beforeEach(() => {
          mocks.platform.OS = "android";
        });

        it("takes the shot from the pending result when the launch never answers", async () => {
          mocks.launchCamera.mockReturnValue(new Promise(() => {}));
          mocks.pendingResult.mockResolvedValue({ canceled: false, assets: [capture] });

          const capturing = captureComposerPhoto({ existingCount: 0, target });
          await vi.waitFor(() => expect(mocks.appStateListeners.size).toBe(1));
          // The draft is remembered on disk for as long as the camera is open.
          expect(JSON.parse(mocks.written.get(marker) ?? "null")).toEqual({ target });
          for (const listener of mocks.appStateListeners) listener("active");

          await expect(capturing).resolves.toEqual({
            attachments: [attached],
            error: null,
            refusal: null,
          });
          expect(mocks.appStateListeners.size).toBe(0);
          expect(mocks.delete).toHaveBeenCalledWith(marker);
          expect(isForegroundHandoffActive()).toBe(false);
        });

        it("keeps waiting for the launch when a return to the app finds no pending result", async () => {
          let answer: (value: unknown) => void = () => {};
          mocks.launchCamera.mockReturnValue(new Promise((resolve) => (answer = resolve)));

          const capturing = captureComposerPhoto({ existingCount: 0 });
          await vi.waitFor(() => expect(mocks.appStateListeners.size).toBe(1));
          for (const listener of mocks.appStateListeners) listener("active");
          await vi.waitFor(() => expect(mocks.pendingResult).toHaveBeenCalledTimes(1));
          answer({ canceled: false, assets: [capture] });

          await expect(capturing).resolves.toEqual({
            attachments: [attached],
            error: null,
            refusal: null,
          });
        });

        it("gives a new process the shot and the thread draft it was taken for", async () => {
          mocks.written.set(marker, JSON.stringify({ target }));
          mocks.pendingResult.mockResolvedValue({ canceled: false, assets: [capture] });

          await expect(takePendingComposerCameraPhoto()).resolves.toEqual({
            target,
            attachments: [attached],
            error: null,
          });
          expect(mocks.delete).toHaveBeenCalledWith(marker);
        });

        it("deletes a recovered shot whose draft is unknown and adds it nowhere", async () => {
          mocks.written.set(marker, JSON.stringify({ target: null }));
          mocks.pendingResult.mockResolvedValue({ canceled: false, assets: [capture] });

          await expect(takePendingComposerCameraPhoto()).resolves.toBeNull();
          expect(mocks.delete).toHaveBeenCalledWith(capture.uri);
          expect(mocks.manipulate).not.toHaveBeenCalled();
        });

        it("does nothing at start when no camera was open", async () => {
          await expect(takePendingComposerCameraPhoto()).resolves.toBeNull();
          expect(mocks.pendingResult).not.toHaveBeenCalled();
        });
      });
    });
  });

  describe("photo library videos", () => {
    const image: ImagePickerAsset = {
      uri: "file:///picker/photo.png",
      type: "image",
      fileName: "photo.png",
      mimeType: "image/png",
      fileSize: 3,
      width: 1,
      height: 1,
    };

    beforeEach(() => {
      mocks.readBase64.mockResolvedValue("YWJj");
    });
    const video: ImagePickerAsset = {
      uri: "file:///picker/clip.mov",
      type: "video",
      fileName: "clip.mov",
      mimeType: "video/quicktime",
      fileSize: 20 * 1024 * 1024,
      base64: null,
      width: 1920,
      height: 1080,
    };

    it("retains mixed photos and videos, keeping video bytes in durable file storage", async () => {
      mocks.pickMedia.mockResolvedValue({ canceled: false, assets: [image, video] });
      mocks.size.mockImplementation((uri: string) =>
        uri.endsWith("clip.mov") ? video.fileSize : 3,
      );

      const result = await pickComposerMedia({ existingCount: 0, maxVideoBytes: 50 * 1024 * 1024 });

      expect(mocks.pickMedia).toHaveBeenCalledWith(
        expect.objectContaining({
          mediaTypes: ["images", "videos"],
          shouldDownloadFromNetwork: true,
        }),
      );
      expect(result).toEqual({
        attachments: [
          expect.objectContaining({
            type: "image",
            fileUri: "file:///documents/t3-composer-attachments/attachment-id-photo.png",
            previewUri: "file:///documents/t3-composer-attachments/attachment-id-photo.png",
          }),
          {
            id: "attachment-id",
            type: "file",
            name: "clip.mov",
            mimeType: "video/quicktime",
            sizeBytes: video.fileSize,
            fileUri: "file:///documents/t3-composer-attachments/attachment-id-clip.mov",
          },
        ],
        error: null,
      });
      expect(mocks.readBase64).not.toHaveBeenCalled();
      expect(mocks.copy).toHaveBeenCalledWith(
        image.uri,
        "file:///documents/t3-composer-attachments/attachment-id-photo.png",
      );
      expect(mocks.copy).toHaveBeenCalledWith(
        video.uri,
        "file:///documents/t3-composer-attachments/attachment-id-clip.mov",
      );
      expect(mocks.delete).not.toHaveBeenCalled();
    });

    it("does not persist videos when the destination lacks file support", async () => {
      mocks.pickMedia.mockResolvedValue({ canceled: false, assets: [video, image] });

      const result = await pickComposerMedia({ existingCount: 0 });

      expect(result.attachments).toEqual([expect.objectContaining({ type: "image" })]);
      expect(result.error).toBe("Video attachments are unavailable here.");
      expect(mocks.copy).not.toHaveBeenCalledWith(video.uri, expect.anything());
    });

    it("uses local video metadata when the picker omits its name, MIME type, or size", async () => {
      mocks.pickMedia.mockResolvedValue({
        canceled: false,
        assets: [{ ...video, fileName: null, mimeType: undefined, fileSize: undefined }],
      });

      const result = await pickComposerMedia({ existingCount: 0, maxVideoBytes: 1024 });

      expect(result.error).toBeNull();
      expect(result.attachments).toEqual([
        expect.objectContaining({
          type: "file",
          name: "clip.mov",
          mimeType: "video/quicktime",
          sizeBytes: 42,
        }),
      ]);
    });

    it.each([
      {
        reason: "actual size exceeds the server limit",
        reported: 42,
        stored: 2 * 1024 * 1024,
        limit: 1024 * 1024,
        error: "'clip.mov' exceeds the 1 MB attachment limit.",
      },
      {
        reason: "stored copy is empty",
        reported: 42,
        stored: 0,
        limit: 1024 * 1024,
        error: "'clip.mov' is empty or could not be read.",
      },
      {
        reason: "server advertises more than the contract limit",
        reported: 51 * 1024 * 1024,
        stored: 42,
        limit: 80 * 1024 * 1024,
        error: "'clip.mov' exceeds the 50 MB attachment limit.",
      },
    ])(
      "rejects a video when $reason while retaining the selected photo",
      async ({ reported, stored, limit, error }) => {
        mocks.pickMedia.mockResolvedValue({
          canceled: false,
          assets: [{ ...video, fileSize: reported }, image],
        });
        mocks.size.mockImplementation((uri: string) => (uri.endsWith("clip.mov") ? stored : 3));

        const result = await pickComposerMedia({ existingCount: 0, maxVideoBytes: limit });

        expect(result).toEqual({
          attachments: [expect.objectContaining({ type: "image" })],
          error,
        });
        if (stored === 0) {
          expect(mocks.delete).toHaveBeenCalledWith(
            "file:///documents/t3-composer-attachments/attachment-id-clip.mov",
          );
        }
      },
    );

    it("applies the remaining attachment slots to photos and videos together", async () => {
      mocks.pickMedia.mockResolvedValue({ canceled: false, assets: [image, video] });

      const result = await pickComposerMedia({
        existingCount: 99,
        maxVideoBytes: 50 * 1024 * 1024,
      });

      expect(result.attachments).toEqual([expect.objectContaining({ type: "image" })]);
      expect(result.error).toBe("You can attach up to 100 attachments per message.");
      expect(mocks.pickMedia).toHaveBeenCalledWith(expect.objectContaining({ selectionLimit: 1 }));
      expect(mocks.copy).not.toHaveBeenCalledWith(video.uri, expect.anything());
    });

    it("reports a native video retrieval error and ends the foreground handoff", async () => {
      mocks.pickMedia.mockRejectedValue(new Error("Could not download video from iCloud."));

      await expect(pickComposerMedia({ existingCount: 0, maxVideoBytes: 1024 })).resolves.toEqual({
        attachments: [],
        error: "Could not download video from iCloud.",
      });
      expect(isForegroundHandoffActive()).toBe(false);
    });
  });

  describe("images chosen through the file picker", () => {
    it.each([
      { name: "photo.bin", mimeType: "image/jpeg", expected: "image/jpeg" },
      { name: "photo.png", mimeType: "image/png", expected: "image/png" },
      { name: "photo.gif", mimeType: "image/gif", expected: "image/gif" },
      { name: "photo.webp", mimeType: "image/webp", expected: "image/webp" },
      { name: "photo.JPG", mimeType: undefined, expected: "image/jpeg" },
      { name: "photo.PNG", mimeType: "application/octet-stream", expected: "image/png" },
      { name: "photo.gif", mimeType: "binary/octet-stream", expected: "image/gif" },
      { name: "photo.webp", mimeType: "application/unknown", expected: "image/webp" },
      { name: "photo.jpg", mimeType: "IMAGE/PNG; charset=binary", expected: "image/png" },
    ])("prepares $name ($mimeType) as $expected", async ({ name, mimeType, expected }) => {
      mocks.pickFile.mockResolvedValue({
        canceled: false,
        assets: [{ uri: `file:///picker/${name}`, name, mimeType, size: 3 }],
      });
      mocks.size.mockReturnValue(3);
      mocks.readBase64.mockResolvedValue("YWJj");

      const result = await pickComposerFiles({ existingCount: 0 });

      const expectedFileUri = `file:///documents/t3-composer-attachments/attachment-id-${name}`;
      expect(result).toEqual({
        files: [
          {
            id: "attachment-id",
            type: "image",
            name,
            mimeType: expected,
            sizeBytes: 3,
            fileUri: expectedFileUri,
            previewUri: expectedFileUri,
          },
        ],
        error: null,
      });
      expect(mocks.readBase64).not.toHaveBeenCalled();
      expect(mocks.manipulate).not.toHaveBeenCalled();
      expect(mocks.delete).not.toHaveBeenCalledWith(expectedFileUri);
    });

    it.each([
      { name: "diagram.svg", mimeType: "image/svg+xml" },
      { name: "photo.heic", mimeType: "image/heic" },
      { name: "photo.tiff", mimeType: "image/tiff" },
      { name: "photo.png", mimeType: "application/pdf" },
      { name: "unknown.bin", mimeType: "application/octet-stream" },
    ])("keeps $name ($mimeType) as a file", async ({ name, mimeType }) => {
      mocks.pickFile.mockResolvedValue({
        canceled: false,
        assets: [{ uri: `file:///picker/${name}`, name, mimeType, size: 42 }],
      });

      const result = await pickComposerFiles({ existingCount: 0 });

      expect(result.error).toBeNull();
      expect(result.files).toEqual([expect.objectContaining({ type: "file", name, mimeType })]);
      expect(mocks.readBase64).not.toHaveBeenCalled();
      expect(mocks.manipulate).not.toHaveBeenCalled();
      expect(mocks.delete).not.toHaveBeenCalled();
    });

    it.each([PROVIDER_SEND_TURN_MAX_IMAGE_BYTES, PROVIDER_SEND_TURN_MAX_IMAGE_BYTES + 1])(
      "classifies a measured %s byte PNG independently of picker metadata and file limit",
      async (size) => {
        mocks.pickFile.mockResolvedValue({
          canceled: false,
          assets: [
            { uri: "file:///picker/photo.png", name: "photo.png", mimeType: "image/png", size: 1 },
          ],
        });
        mocks.size.mockReturnValue(size);
        mocks.readBase64.mockResolvedValue("YWJj");

        const result = await pickComposerFiles({
          existingCount: 0,
          maxBytes: size > PROVIDER_SEND_TURN_MAX_IMAGE_BYTES ? size : 1024,
        });

        expect(result.error).toBeNull();
        expect(result.files[0]?.type).toBe(
          size > PROVIDER_SEND_TURN_MAX_IMAGE_BYTES ? "file" : "image",
        );
        expect(isComposerImageAttachment(result.files[0]!)).toBe(
          size <= PROVIDER_SEND_TURN_MAX_IMAGE_BYTES,
        );
        expect(mocks.readBase64).not.toHaveBeenCalled();
      },
    );

    it.each([false, true])("fits a large PNG with oversized output: %s", async (oversized) => {
      const header = Buffer.alloc(24);
      Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(header);
      header.write("IHDR", 12);
      header.writeUInt32BE(4000, 16);
      header.writeUInt32BE(3000, 20);
      mocks.size.mockImplementation((uri: string) => {
        if (uri === "file:///cache/fitted.png") {
          return oversized ? PROVIDER_SEND_TURN_MAX_IMAGE_BYTES + 1 : 3;
        }
        return header.length;
      });
      mocks.open.mockReturnValue({
        readBytes: vi.fn().mockResolvedValueOnce(new Uint8Array(header)).mockResolvedValue(new Uint8Array()),
        close: vi.fn(),
      });
      const resize = vi.fn();
      const renderAsync = vi.fn(async () => ({
        width: 4000,
        height: 3000,
        release: vi.fn(),
        saveAsync: vi.fn(async () => ({
          uri: "file:///cache/fitted.png",
        })),
      }));
      mocks.manipulate.mockImplementation(() => {
        const context = {
          resize: (size: unknown) => {
            resize(size);
            return context;
          },
          renderAsync,
        };
        return context;
      });
      mocks.pickFile.mockResolvedValue({
        canceled: false,
        assets: [{ uri: "file:///picker/photo.png", name: "photo.png", mimeType: "image/png" }],
      });

      const result = await pickComposerFiles({ existingCount: 0 });

      const expectedFileUri = "file:///documents/t3-composer-attachments/attachment-id-photo.png";
      expect(resize).toHaveBeenCalledWith({ width: 2000, height: 1500 });
      expect(mocks.readBase64).not.toHaveBeenCalled();
      expect(result).toEqual({
        files: [
          expect.objectContaining({
            type: "image",
            mimeType: "image/png",
            sizeBytes: oversized ? header.length : 3,
            fileUri: expectedFileUri,
            previewUri: expectedFileUri,
          }),
        ],
        error: null,
      });
      expect((result.files[0] as { dataUrl?: string } | undefined)?.dataUrl).toBeUndefined();
      expect(mocks.delete).toHaveBeenCalledWith("file:///cache/fitted.png");
    });

    it("releases the owned copy when persisting a fitted image fails", async () => {
      const header = Buffer.alloc(24);
      Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(header);
      header.write("IHDR", 12);
      header.writeUInt32BE(4000, 16);
      header.writeUInt32BE(3000, 20);
      mocks.open.mockReturnValue({
        readBytes: vi.fn().mockResolvedValueOnce(new Uint8Array(header)).mockResolvedValue(new Uint8Array()),
        close: vi.fn(),
      });
      mocks.manipulate.mockImplementation(() => {
        const context = {
          resize: () => context,
          renderAsync: async () => ({
            width: 4000,
            height: 3000,
            release: vi.fn(),
            saveAsync: async () => ({ uri: "file:///cache/fitted.png" }),
          }),
        };
        return context;
      });
      mocks.pickFile.mockResolvedValue({
        canceled: false,
        assets: [{ uri: "file:///picker/photo.png", name: "photo.png", mimeType: "image/png" }],
      });
      mocks.copy
        .mockResolvedValueOnce(undefined)
        .mockRejectedValueOnce(new Error("unreadable image"));

      expect(await pickComposerFiles({ existingCount: 0 })).toEqual({
        files: [],
        error: "unreadable image",
      });
      expect(mocks.delete).toHaveBeenCalledWith(
        "file:///documents/t3-composer-attachments/attachment-id-photo.png",
      );
      expect(mocks.delete).toHaveBeenCalledWith("file:///cache/fitted.png");
    });
  });

  it("copies picked files into app-owned storage without loading their contents", async () => {
    mocks.pickFile.mockResolvedValue({
      canceled: false,
      assets: [
        {
          uri: "file:///downloads/report.pdf",
          name: "report.pdf",
          mimeType: "application/pdf",
          size: 42,
        },
      ],
    });

    await expect(pickComposerFiles({ existingCount: 0 })).resolves.toEqual({
      files: [
        {
          id: "attachment-id",
          type: "file",
          name: "report.pdf",
          mimeType: "application/pdf",
          sizeBytes: 42,
          fileUri: "file:///documents/t3-composer-attachments/attachment-id-report.pdf",
        },
      ],
      error: null,
    });
    expect(mocks.copy).toHaveBeenCalledWith(
      "file:///downloads/report.pdf",
      "file:///documents/t3-composer-attachments/attachment-id-report.pdf",
    );
  });

  it("keeps the app-owned copy of a long valid filename within the filesystem limit", async () => {
    const name = `${"a".repeat(246)}.txt`;
    mocks.pickFile.mockResolvedValue({
      canceled: false,
      assets: [{ uri: "file:///downloads/long.txt", name, mimeType: "text/plain", size: 42 }],
    });

    const result = await pickComposerFiles({ existingCount: 0 });

    expect(result.error).toBeNull();
    expect(result.files.map((file) => file.name)).toEqual([name]);
    // The stored basename fills the 255-byte limit and keeps the extension.
    expect(result.files[0]).toMatchObject({
      fileUri: `file:///documents/t3-composer-attachments/attachment-id-${"a".repeat(237)}.txt`,
    });
  });

  it("preserves Android picker metadata instead of using the content URI document id", async () => {
    const uri = "content://com.android.providers.media.documents/document/video%3A18";
    mocks.pickFile.mockResolvedValue({
      canceled: false,
      assets: [
        {
          uri,
          name: "preview-h264.mp4",
          mimeType: "video/mp4",
          size: 620_992,
          lastModified: 0,
        },
      ],
    });
    mocks.size.mockReturnValue(620_992);

    await expect(pickComposerFiles({ existingCount: 0 })).resolves.toEqual({
      files: [
        {
          id: "attachment-id",
          type: "file",
          name: "preview-h264.mp4",
          mimeType: "video/mp4",
          sizeBytes: 620_992,
          fileUri: "file:///documents/t3-composer-attachments/attachment-id-preview-h264.mp4",
        },
      ],
      error: null,
    });
    expect(mocks.pickFile).toHaveBeenCalledWith({ multiple: true, copyToCacheDirectory: true });
    expect(mocks.copy).toHaveBeenCalledWith(
      uri,
      "file:///documents/t3-composer-attachments/attachment-id-preview-h264.mp4",
    );
    expect(mocks.delete).not.toHaveBeenCalled();
  });

  it("persists provider selections that require a readable cache copy", async () => {
    const providerUri = "content://cloud-provider/documents/clip";
    const cachedUri = "file:///cache/DocumentPicker/clip.mp4";
    mocks.pickFile.mockImplementation(async (options) => ({
      canceled: false,
      assets: [
        {
          uri: options.copyToCacheDirectory ? cachedUri : providerUri,
          name: "Cloud recording.mp4",
          mimeType: "video/mp4",
          size: 42,
          lastModified: 0,
        },
      ],
    }));
    mocks.copy.mockImplementation((uri: string) => {
      if (uri === providerUri) throw new Error("The provider URI is not directly readable.");
    });

    const result = await pickComposerFiles({ existingCount: 0 });

    expect(result.error).toBeNull();
    expect(result.files).toEqual([
      expect.objectContaining({
        name: "Cloud recording.mp4",
        fileUri: "file:///documents/t3-composer-attachments/attachment-id-Cloud recording.mp4",
      }),
    ]);
    expect(mocks.copy).toHaveBeenCalledWith(cachedUri, result.files[0]!.fileUri);
  });

  it("ends the foreground handoff when the picker is canceled without copying files", async () => {
    mocks.pickFile.mockImplementation(async () => {
      expect(isForegroundHandoffActive()).toBe(true);
      return { canceled: true, assets: null };
    });

    await expect(pickComposerFiles({ existingCount: 0 })).resolves.toEqual({
      files: [],
      error: null,
    });

    expect(isForegroundHandoffActive()).toBe(false);
    expect(mocks.copy).not.toHaveBeenCalled();
    expect(mocks.open).not.toHaveBeenCalled();
  });

  it("does not open the picker when the draft has no remaining attachment slots", async () => {
    await expect(pickComposerFiles({ existingCount: 100 })).resolves.toEqual({
      files: [],
      error: "You can attach up to 100 files per message.",
    });

    expect(mocks.pickFile).not.toHaveBeenCalled();
    expect(isForegroundHandoffActive()).toBe(false);
  });

  it("rejects files that exceed the environment's advertised upload limit", async () => {
    mocks.pickFile.mockResolvedValue({
      canceled: false,
      assets: [
        {
          uri: "file:///downloads/archive.zip",
          name: "archive.zip",
          mimeType: "application/zip",
          size: 2 * 1024 * 1024,
        },
      ],
    });

    await expect(pickComposerFiles({ existingCount: 0, maxBytes: 1024 * 1024 })).resolves.toEqual({
      files: [],
      error: "'archive.zip' exceeds the 1 MB attachment limit.",
    });
    expect(mocks.copy).not.toHaveBeenCalled();
  });

  it("rejects a file that grew after the picker reported its size", async () => {
    mocks.pickFile.mockResolvedValue({
      canceled: false,
      assets: [
        {
          uri: "file:///downloads/archive.zip",
          name: "archive.zip",
          mimeType: "application/zip",
          size: 42,
        },
      ],
    });
    mocks.size.mockReturnValue(2 * 1024 * 1024);

    await expect(pickComposerFiles({ existingCount: 0, maxBytes: 1024 * 1024 })).resolves.toEqual({
      files: [],
      error: "'archive.zip' exceeds the 1 MB attachment limit.",
    });
    expect(mocks.copy).not.toHaveBeenCalled();
  });

  it("stops copying an unknown-size content URI when it exceeds the attachment limit", async () => {
    const maxBytes = 1024 * 1024;
    let remainingBytes = maxBytes + 1;
    const source = {
      readBytes: vi.fn((length: number) => {
        const size = Math.min(length, remainingBytes);
        remainingBytes -= size;
        return new Uint8Array(size);
      }),
      close: vi.fn(),
    };
    const destination = { writeBytes: vi.fn(), close: vi.fn() };
    mocks.open.mockImplementation((uri: string) =>
      uri.startsWith("content:") ? source : destination,
    );

    await expect(
      persistComposerAttachmentFile("content://shared/large", "large.bin", maxBytes),
    ).rejects.toThrow("'large.bin' exceeds the 1 MB attachment limit.");

    expect(source.close).toHaveBeenCalledOnce();
    expect(destination.close).toHaveBeenCalledOnce();
    expect(mocks.delete).toHaveBeenCalledWith(
      "file:///documents/t3-composer-attachments/attachment-id-large.bin",
    );
    expect(mocks.copy).not.toHaveBeenCalled();
  });

  it("rejects a copy that delivered more bytes than the source reported", async () => {
    const maxBytes = 1024 * 1024;
    mocks.size.mockImplementation((uri: string) =>
      uri.startsWith("content:") ? 42 : 2 * 1024 * 1024,
    );

    await expect(
      persistComposerAttachmentFile("content://shared/liar", "liar.bin", maxBytes),
    ).rejects.toThrow("'liar.bin' exceeds the 1 MB attachment limit.");

    expect(mocks.copy).toHaveBeenCalledOnce();
    expect(mocks.delete).toHaveBeenCalledWith(
      "file:///documents/t3-composer-attachments/attachment-id-liar.bin",
    );
  });

  it.each([0, undefined])("copies an Android SAF file when the picker size is %s", async (size) => {
    const reader = {
      readBytes: vi
        .fn()
        .mockReturnValueOnce(new Uint8Array(42))
        .mockReturnValueOnce(new Uint8Array()),
      close: vi.fn(),
    };
    const writer = { writeBytes: vi.fn(), close: vi.fn() };
    mocks.size.mockImplementation((uri: string) => (uri.startsWith("content:") ? 0 : 42));
    mocks.open.mockImplementation((uri: string) => (uri.startsWith("content:") ? reader : writer));
    mocks.pickFile.mockResolvedValue({
      canceled: false,
      assets: [
        {
          uri: "content://shared/report",
          name: "report.pdf",
          mimeType: "application/pdf",
          size,
        },
      ],
    });

    await expect(pickComposerFiles({ existingCount: 0 })).resolves.toEqual({
      files: [
        {
          id: "attachment-id",
          type: "file",
          name: "report.pdf",
          mimeType: "application/pdf",
          sizeBytes: 42,
          fileUri: "file:///documents/t3-composer-attachments/attachment-id-report.pdf",
        },
      ],
      error: null,
    });
  });

  it("uses the remaining slot for the first valid file after an oversized selection", async () => {
    mocks.pickFile.mockResolvedValue({
      canceled: false,
      assets: [
        {
          uri: "file:///downloads/huge.zip",
          name: "huge.zip",
          mimeType: "application/zip",
          size: 2 * 1024 * 1024,
        },
        {
          uri: "file:///downloads/report.pdf",
          name: "report.pdf",
          mimeType: "application/pdf",
          size: 42,
        },
      ],
    });

    const result = await pickComposerFiles({ existingCount: 99, maxBytes: 1024 * 1024 });

    expect(result.files.map((file) => file.name)).toEqual(["report.pdf"]);
  });

  it("removes the partial destination file when a copy fails midway", async () => {
    mocks.copy.mockImplementation(() => {
      throw new Error("disk full");
    });

    await expect(
      persistComposerAttachmentFile("file:///downloads/report.pdf", "report.pdf"),
    ).rejects.toThrow("disk full");

    expect(mocks.delete).toHaveBeenCalledWith(
      "file:///documents/t3-composer-attachments/attachment-id-report.pdf",
    );
  });

  it("deletes app-owned attachments without touching user-owned files", async () => {
    await removePersistedComposerAttachmentFile(
      "file:///documents/t3-composer-attachments/report.pdf",
    );
    await removePersistedComposerAttachmentFile("file:///downloads/report.pdf");

    expect(mocks.delete).toHaveBeenCalledOnce();
    expect(mocks.delete).toHaveBeenCalledWith(
      "file:///documents/t3-composer-attachments/report.pdf",
    );
  });

  it("removes a restored attachment from the current iOS document container", async () => {
    const fileName = "33333333-3333-4333-8333-333333333333-report%20%23.pdf";
    const oldUri = `file:///private/var/mobile/Containers/Data/Application/11111111-1111-4111-8111-111111111111/Documents/t3-composer-attachments/${fileName}`;
    mocks.documentUri =
      "file:///var/mobile/Containers/Data/Application/22222222-2222-4222-8222-222222222222/Documents";

    await removePersistedComposerAttachmentFile(oldUri);
    await removePersistedComposerAttachmentFile(
      `file:///var/mobile/Containers/Shared/FileProvider/other/Documents/t3-composer-attachments/${fileName}`,
    );
    await removePersistedComposerAttachmentFile(
      `${mocks.documentUri}/t3-composer-attachments/..%2F..%2Fsender.pdf`,
    );

    expect(mocks.delete.mock.calls).toEqual([
      [`${mocks.documentUri}/t3-composer-attachments/${fileName}`],
    ]);
  });

  it("rechecks preview ownership after loading the native filesystem", async () => {
    const fileName = "33333333-3333-4333-8333-333333333333-recording.mp4";
    const oldUri = `file:///private/var/mobile/Containers/Data/Application/11111111-1111-4111-8111-111111111111/Documents/t3-composer-attachments/${fileName}`;
    mocks.documentUri =
      "file:///var/mobile/Containers/Data/Application/22222222-2222-4222-8222-222222222222/Documents";
    const currentUri = `${mocks.documentUri}/t3-composer-attachments/${fileName}`;

    const deleting = removePersistedComposerAttachmentFile(oldUri);
    const release = retainComposerAttachmentFile(currentUri, () => {});
    try {
      await deleting;
      expect(mocks.delete).not.toHaveBeenCalled();
    } finally {
      release();
    }

    await removePersistedComposerAttachmentFile(oldUri);
    expect(mocks.delete.mock.calls).toEqual([[currentUri]]);
  });

  it("copies an open-in-place source from its actual container without rebasing it", async () => {
    const sourceUri =
      "file:///var/mobile/Containers/Data/Application/11111111-1111-4111-8111-111111111111/Documents/t3-composer-attachments/33333333-3333-4333-8333-333333333333-report.pdf";
    mocks.documentUri =
      "file:///var/mobile/Containers/Data/Application/22222222-2222-4222-8222-222222222222/Documents";

    await persistComposerAttachmentFile(sourceUri, "report.pdf");

    expect(mocks.copy).toHaveBeenCalledWith(
      sourceUri,
      `${mocks.documentUri}/t3-composer-attachments/attachment-id-report.pdf`,
    );
    expect(mocks.delete).not.toHaveBeenCalled();
  });
});
