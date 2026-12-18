import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { PROVIDER_SEND_TURN_MAX_IMAGE_BYTES } from "@goat2/contracts";

const state = vi.hoisted(() => ({
  files: new Map<string, Uint8Array>(),
  base64Calls: [] as string[],
  saveBase64Flags: [] as Array<boolean | undefined>,
  readHeaderLengths: [] as number[],
  renders: 0,
}));

const picker = vi.hoisted(() => ({
  launchImageLibraryAsync: vi.fn(),
  getDocumentAsync: vi.fn(),
  requestCameraPermissionsAsync: vi.fn(async () => ({ granted: true, status: "granted", canAskAgain: true })),
  launchCameraAsync: vi.fn(),
  getPendingResultAsync: vi.fn(async () => null),
}));

vi.mock("expo-image-picker", () => picker);
vi.mock("expo-document-picker", () => ({ getDocumentAsync: picker.getDocumentAsync }));
vi.mock("react-native", () => ({
  Platform: { OS: "android" },
  AppState: {
    addEventListener: () => ({ remove: () => undefined }),
  },
}));
vi.mock("./uuid", () => {
  let next = 0;
  return { uuidv4: () => `zc-${(next += 1)}` };
});

vi.mock("expo-image-manipulator", () => {
  const manipulate = (source: string | { width: number; height: number }) => {
    let size = typeof source === "string" ? { width: 4000, height: 3000 } : source;
    const context = {
      resize: (next: { width: number; height: number }) => {
        size = next;
        return context;
      },
      renderAsync: async () => ({
        ...size,
        release: () => undefined,
        saveAsync: async (options: { format: string; base64?: boolean }) => {
          state.saveBase64Flags.push(options.base64);
          state.renders += 1;
          const uri = `file:///cache/ImageManipulator/render-${state.renders}.${options.format}`;
          state.files.set(uri, new Uint8Array([0xff, 0xd8, 0xff, 0xd9]));
          return options.base64 ? { uri, base64: "/9j/2Q==" } : { uri };
        },
      }),
    };
    return context;
  };
  return { ImageManipulator: { manipulate }, SaveFormat: { JPEG: "jpeg", PNG: "png" } };
});

vi.mock("expo-file-system", () => {
  const join = (parent: string | { readonly uri: string }, name?: string) => {
    const base = typeof parent === "string" ? parent : parent.uri;
    return name ? `${base.replace(/\/$/, "")}/${name}` : base;
  };
  class File {
    readonly uri: string;
    constructor(parent: string | { readonly uri: string }, name?: string) {
      this.uri = join(parent, name);
    }
    get name(): string {
      return this.uri.split("/").at(-1) ?? "";
    }
    get exists(): boolean {
      return state.files.has(this.uri);
    }
    get type(): string {
      if (this.uri.endsWith(".png")) return "image/png";
      if (this.uri.endsWith(".heic")) return "image/heic";
      return "image/jpeg";
    }
    get size(): number | null {
      return state.files.get(this.uri)?.byteLength ?? null;
    }
    open() {
      const data = state.files.get(this.uri);
      if (!data) throw new Error("missing file");
      let offset = 0;
      return {
        readBytes: async (length: number) => {
          state.readHeaderLengths.push(length);
          const slice = data.slice(offset, offset + length);
          offset += slice.byteLength;
          return slice;
        },
        close: () => undefined,
      };
    }
    async base64(): Promise<string> {
      state.base64Calls.push(this.uri);
      const data = state.files.get(this.uri);
      if (!data) throw new Error("missing file");
      return Buffer.from(data).toString("base64");
    }
    async copy(destination: { readonly uri: string }): Promise<void> {
      const data = state.files.get(this.uri);
      if (!data) throw new Error("missing file");
      state.files.set(destination.uri, new Uint8Array(data));
    }
    write(content: string | Uint8Array): void {
      const bytes = typeof content === "string" ? new TextEncoder().encode(content) : new Uint8Array(content);
      state.files.set(this.uri, bytes);
    }
    create(): void {
      state.files.set(this.uri, new Uint8Array());
    }
    delete(): void {
      state.files.delete(this.uri);
    }
  }
  class Directory {
    readonly uri: string;
    constructor(parent: string | { readonly uri: string }, name?: string) {
      this.uri = join(parent, name);
    }
    create(): void {}
  }
  return {
    File,
    Directory,
    FileMode: { ReadOnly: "r", WriteOnly: "w" },
    Paths: { cache: new Directory("file:///cache"), document: new Directory("file:///documents") },
  };
});

import {
  captureComposerPhoto,
  convertPastedImagesToAttachments,
  pickComposerFiles,
  pickComposerImages,
  pickComposerMedia,
} from "./composerImages";

function makePngBytes(width: number, height: number, totalBytes: number): Uint8Array {
  const bytes = new Uint8Array(Math.max(33, totalBytes));
  bytes.set([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], 0);
  const view = new DataView(bytes.buffer);
  view.setUint32(8, 13);
  bytes.set([0x49, 0x48, 0x44, 0x52], 12);
  view.setUint32(16, width);
  view.setUint32(20, height);
  return bytes;
}

beforeEach(() => {
  state.files.clear();
  state.base64Calls.length = 0;
  state.saveBase64Flags.length = 0;
  state.readHeaderLengths.length = 0;
  state.renders = 0;
  picker.launchImageLibraryAsync.mockReset();
  picker.getDocumentAsync.mockReset();
  picker.launchCameraAsync.mockReset();
});

describe("zero-JS-copy composer image pipeline", () => {
  it("picks and resizes large library photos without calling File.base64() or saveAsync(base64: true)", async () => {
    const oversizedPng = "file:///cache/ImagePicker/big.png";
    const heic = "file:///cache/ImagePicker/shot.heic";
    state.files.set(oversizedPng, makePngBytes(4000, 3000, 2 * 1024 * 1024));
    state.files.set(heic, new Uint8Array(1024 * 1024));
    picker.launchImageLibraryAsync.mockResolvedValueOnce({
      canceled: false,
      assets: [
        { uri: oversizedPng, type: "image", mimeType: "image/png", fileName: "big.png" },
        { uri: heic, type: "image", mimeType: "image/heic", fileName: "shot.heic" },
      ],
    });

    const result = await pickComposerMedia({ existingCount: 0 });

    expect(result.error).toBeNull();
    expect(result.attachments).toHaveLength(2);
    expect(state.base64Calls).toEqual([]);
    expect(state.saveBase64Flags).toEqual([false, false]);
    expect(state.readHeaderLengths.every((len) => len <= 256 * 1024)).toBe(true);
    for (const attachment of result.attachments) {
      expect(attachment.type).toBe("image");
      expect(attachment.fileUri).toMatch(/^file:\/\/\/documents\/t3-composer-attachments\//);
      if (attachment.type === "image") {
        expect(attachment.dataUrl).toBeUndefined();
        expect(attachment.previewUri).toBe(attachment.fileUri);
      }
      expect(state.files.has(attachment.fileUri!)).toBe(true);
    }
    // Picker copies and manipulator temp renders are deleted in finally.
    expect(state.files.has(oversizedPng)).toBe(false);
    expect(state.files.has(heic)).toBe(false);
    expect([...state.files.keys()].every((uri) => uri.startsWith("file:///documents/t3-composer-attachments/"))).toBe(true);
  });

  it("picks document images without File.base64(), persists only the final owned file, and deletes picker/render copies", async () => {
    const docPng = "file:///cache/DocumentPicker/abc/diagram.png";
    state.files.set(docPng, makePngBytes(3200, 2400, 512 * 1024));
    picker.getDocumentAsync.mockResolvedValueOnce({
      canceled: false,
      assets: [{ uri: docPng, name: "diagram.png", mimeType: "image/png", size: 512 * 1024 }],
    });

    const result = await pickComposerFiles({ existingCount: 0 });

    expect(result.error).toBeNull();
    expect(result.files).toHaveLength(1);
    const [image] = result.files;
    expect(image?.type).toBe("image");
    expect(image?.fileUri).toMatch(/^file:\/\/\/documents\/t3-composer-attachments\//);
    if (image?.type === "image") {
      expect(image.dataUrl).toBeUndefined();
      expect(image.previewUri).toBe(image.fileUri);
    }
    expect(state.base64Calls).toEqual([]);
    expect(state.saveBase64Flags).toEqual([false]);
    expect(state.files.has(docPng)).toBe(false);
    expect([...state.files.keys()]).toEqual([image!.fileUri]);
  });

  it("keeps pickComposerImages file-backed without File.base64() and retains only the preview file", async () => {
    const png = "file:///cache/ImagePicker/small.png";
    state.files.set(png, makePngBytes(800, 600, 4096));
    picker.launchImageLibraryAsync.mockResolvedValueOnce({
      canceled: false,
      assets: [{ uri: png, type: "image", mimeType: "image/png", fileName: "small.png" }],
    });

    const result = await pickComposerImages({ existingCount: 0 });

    expect(result.error).toBeNull();
    expect(state.base64Calls).toEqual([]);
    expect(result.images).toHaveLength(1);
    expect(result.images[0]?.dataUrl).toBeUndefined();
    expect(result.images[0]?.previewUri).toBe(png);
    expect(result.images[0]?.fileUri).toBe(png);
    expect(state.files.has(png)).toBe(true);
  });

  it("captures camera photos and converts pasted images without File.base64() or saveAsync(base64: true)", async () => {
    const cameraUri = "file:///cache/ImagePicker/camera.jpg";
    state.files.set(cameraUri, new Uint8Array(256 * 1024));
    picker.launchCameraAsync.mockResolvedValueOnce({
      canceled: false,
      assets: [{ uri: cameraUri, fileName: "camera.jpg" }],
    });

    const shot = await captureComposerPhoto({ existingCount: 0 });
    expect(shot.error).toBeNull();
    expect(shot.attachments).toHaveLength(1);
    expect(shot.attachments[0]?.dataUrl).toBeUndefined();
    expect(shot.attachments[0]?.fileUri).toMatch(/^file:\/\/\/documents\/t3-composer-attachments\//);
    expect(state.files.has(cameraUri)).toBe(false);

    const pasted = "file:///app/tmp/t3-composer-paste/clip.png";
    state.files.set(pasted, makePngBytes(1200, 800, PROVIDER_SEND_TURN_MAX_IMAGE_BYTES - 1024));
    const converted = await convertPastedImagesToAttachments({ uris: [pasted], existingCount: 0 });
    expect(converted.error).toBeNull();
    expect(converted.attachments).toHaveLength(1);
    expect(converted.attachments[0]?.dataUrl).toBeUndefined();
    expect(converted.attachments[0]?.fileUri).toMatch(/^file:\/\/\/documents\/t3-composer-attachments\//);
    expect(state.files.has(pasted)).toBe(false);
    expect(state.base64Calls).toEqual([]);
    expect(state.saveBase64Flags.every((flag) => flag === false)).toBe(true);
  });
});
