import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { PROVIDER_SEND_TURN_MAX_ATTACHMENTS } from "@goat2/contracts";

// Picker, manipulator and preview copies in the app cache, and the attachment copies in documents.
const fs = vi.hoisted(() => ({
  files: new Map<string, { base64: string; modifiedAt: number | null; createdAt?: number | null }>(),
  directories: new Set<string>(),
  renders: 0,
}));

const picker = vi.hoisted(() => ({
  launchImageLibraryAsync: vi.fn(),
  getDocumentAsync: vi.fn(),
}));

const clipboard = vi.hoisted(() => ({
  hasImageAsync: vi.fn(async () => true),
  getImageAsync: vi.fn(),
  hasStringAsync: vi.fn(async () => false),
  getStringAsync: vi.fn(),
}));

vi.mock("expo-image-picker", () => ({ launchImageLibraryAsync: picker.launchImageLibraryAsync }));
vi.mock("expo-document-picker", () => ({ getDocumentAsync: picker.getDocumentAsync }));
vi.mock("expo-clipboard", () => clipboard);
vi.mock("./uuid", () => {
  let next = 0;
  return { uuidv4: () => `id-${(next += 1)}` };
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
        saveAsync: async (options: { format: string }) => {
          fs.renders += 1;
          const uri = `file:///cache/ImageManipulator/render-${fs.renders}.${options.format}`;
          fs.files.set(uri, { base64: "cmVuZGVyZWQ=", modifiedAt: null });
          return { uri, base64: "cmVuZGVyZWQ=" };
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
      return fs.files.has(this.uri);
    }
    get type(): string {
      return "";
    }
    get size(): number | null {
      const entry = fs.files.get(this.uri);
      return entry ? Math.floor((entry.base64.replace(/=+$/, "").length * 3) / 4) : null;
    }
    get modificationTime(): number | null {
      return fs.files.get(this.uri)?.modifiedAt ?? null;
    }
    get creationTime(): number | null {
      return fs.files.get(this.uri)?.createdAt ?? null;
    }
    open() {
      const entry = fs.files.get(this.uri);
      if (!entry) throw new Error("missing file");
      const data = Buffer.from(entry.base64, "base64");
      let offset = 0;
      return {
        readBytes: async (length: number) => {
          const slice = data.subarray(offset, offset + length);
          offset += slice.byteLength;
          return new Uint8Array(slice);
        },
        close: () => undefined,
      };
    }
    async base64(): Promise<string> {
      const entry = fs.files.get(this.uri);
      if (!entry) throw new Error("missing file");
      return entry.base64;
    }
    async copy(destination: { readonly uri: string }): Promise<void> {
      const entry = fs.files.get(this.uri);
      if (!entry) throw new Error("missing file");
      fs.files.set(destination.uri, { ...entry, modifiedAt: null });
    }
    write(content: string, options?: { encoding?: string }): void {
      const base64 = options?.encoding === "base64" ? content : Buffer.from(content, "utf8").toString("base64");
      fs.files.set(this.uri, { base64, modifiedAt: null });
    }
    create(): void {
      fs.files.set(this.uri, { base64: "", modifiedAt: null });
    }
    delete(): void {
      if (!fs.files.delete(this.uri)) throw new Error("missing file");
    }
  }
  class Directory {
    readonly uri: string;
    constructor(parent: string | { readonly uri: string }, name?: string) {
      this.uri = join(parent, name);
    }
    get exists(): boolean {
      const prefix = `${this.uri}/`;
      return fs.directories.has(this.uri) || [...fs.files.keys()].some((uri) => uri.startsWith(prefix));
    }
    create(): void {
      fs.directories.add(this.uri);
    }
    delete(): void {
      fs.directories.delete(this.uri);
    }
    list(): Array<File | Directory> {
      const prefix = `${this.uri}/`;
      const children = new Map<string, File | Directory>();
      for (const uri of [...fs.files.keys(), ...fs.directories]) {
        if (!uri.startsWith(prefix)) continue;
        const [head, ...rest] = uri.slice(prefix.length).split("/");
        if (!head) continue;
        children.set(head, rest.length === 0 && fs.files.has(uri) ? new File(uri) : new Directory(this, head));
      }
      return [...children.values()];
    }
  }
  return {
    File,
    Directory,
    FileMode: { ReadOnly: "r", WriteOnly: "w" },
    Paths: { cache: new Directory("file:///cache"), document: new Directory("file:///documents") },
  };
});

import {
  composerAttachmentInlineUri,
  COMPOSER_TEMP_FILE_MAX_AGE_MS,
  isComposerTempCacheFileUri,
  pasteComposerClipboard,
  pickComposerFiles,
  pickComposerDraftImages,
  pickComposerImages,
  pickComposerMedia,
  sweepStaleComposerTempFiles,
} from "./composerImages";

const PNG_BASE64 = "iVBORw0KGgo="; // Too short for a header, so the original passes through unscaled.
const HOUR_MS = 60 * 60 * 1000;

function put(
  uri: string,
  base64 = PNG_BASE64,
  modifiedAt: number | null = null,
  createdAt: number | null = null,
): string {
  fs.files.set(uri, { base64, modifiedAt, createdAt });
  return uri;
}

const u32 = (n: number) => [(n >>> 24) & 0xff, (n >>> 16) & 0xff, (n >>> 8) & 0xff, n & 0xff];
/** The start of a PNG whose header says it is width x height, enough for the dimension reader. */
const pngHeaderBase64 = (width: number, height: number) =>
  Buffer.from([
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, ...u32(13), 0x49, 0x48, 0x44, 0x52,
    ...u32(width), ...u32(height), 8, 6, 0, 0, 0,
  ]).toString("base64");

function pickedAssets(assets: ReadonlyArray<Record<string, unknown>>) {
  picker.launchImageLibraryAsync.mockResolvedValueOnce({ canceled: false, assets });
}

beforeEach(() => {
  fs.files.clear();
  fs.directories.clear();
  fs.renders = 0;
  picker.launchImageLibraryAsync.mockReset();
  picker.getDocumentAsync.mockReset();
});

describe("library picks delete their temp files", () => {
  it("deletes the picker copies and every render once a photo is attached, persisting owned files", async () => {
    const png = put("file:///cache/ImagePicker/a.png");
    const heic = put("file:///cache/ImagePicker/b.heic", "aGVpYw==");
    pickedAssets([
      { uri: png, type: "image", mimeType: "image/png", fileName: "a.png" },
      { uri: heic, type: "image", mimeType: "image/heic", fileName: "b.heic" },
    ]);

    const result = await pickComposerMedia({ existingCount: 0 });

    expect(result.error).toBeNull();
    expect(result.attachments).toHaveLength(2);
    for (const attachment of result.attachments) {
      expect(attachment.type).toBe("image");
      expect(attachment.fileUri).toMatch(/^file:\/\/\/documents\/t3-composer-attachments\//);
      if (attachment.type === "image") {
        expect(attachment.dataUrl).toBeUndefined();
        expect(attachment.previewUri).toBe(attachment.fileUri);
      }
    }
    expect(fs.renders).toBe(1);
    expect(fs.files.has(png)).toBe(false);
    expect(fs.files.has(heic)).toBe(false);
    expect([...fs.files.keys()]).toEqual(result.attachments.map((attachment) => attachment.fileUri));
  });

  it("deletes the picker copy of a picked video once its documents copy exists", async () => {
    const video = put("file:///cache/ImagePicker/clip.mp4", "dmlkZW8=");
    pickedAssets([{ uri: video, type: "video", mimeType: "video/mp4", fileName: "clip.mp4", fileSize: 5 }]);

    const result = await pickComposerMedia({ existingCount: 0, maxVideoBytes: 1024 });

    expect(result.error).toBeNull();
    const [attachment] = result.attachments;
    expect(attachment?.fileUri).toMatch(/^file:\/\/\/documents\//);
    expect(fs.files.has(attachment!.fileUri!)).toBe(true);
    expect(fs.files.has(video)).toBe(false);
  });

  it("deletes refused and over-limit picks, and leaves files outside the picker cache alone", async () => {
    const refused = put("file:///cache/ImagePicker/notes.pdf");
    const outside = put("file:///photos/person.png");
    const overflow = put("file:///cache/ImagePicker/over.png");
    pickedAssets([
      { uri: refused, type: "document", mimeType: "application/pdf", fileName: "notes.pdf" },
      { uri: outside, type: "image", mimeType: "image/png", fileName: "person.png" },
      { uri: overflow, type: "image", mimeType: "image/png", fileName: "over.png" },
    ]);

    const result = await pickComposerMedia({ existingCount: PROVIDER_SEND_TURN_MAX_ATTACHMENTS - 1 });

    expect(result.attachments).toHaveLength(1);
    expect(result.error).toContain("up to");
    expect(fs.files.has(refused)).toBe(false);
    expect(fs.files.has(overflow)).toBe(false);
    expect(fs.files.has(outside)).toBe(true);
  });

  it("keeps the readable preview file pickComposerImages promises, and the stale sweep keeps it too", async () => {
    const png = put("file:///cache/ImagePicker/keep.png", PNG_BASE64, Date.now() - 2 * COMPOSER_TEMP_FILE_MAX_AGE_MS);
    const heic = put("file:///cache/ImagePicker/photo.heic", "aGVpYw==");
    pickedAssets([
      { uri: png, type: "image", mimeType: "image/png", fileName: "keep.png" },
      { uri: heic, type: "image", mimeType: "image/heic", fileName: "photo.heic" },
    ]);

    const { images } = await pickComposerImages({ existingCount: 0 });

    expect(images.map((image) => image.previewUri)).toEqual([png, "file:///cache/ImageManipulator/render-1.jpeg"]);
    expect(fs.files.has(png)).toBe(true);
    expect(fs.files.has("file:///cache/ImageManipulator/render-1.jpeg")).toBe(true);
    expect(fs.files.has(heic)).toBe(false);
    expect((await sweepStaleComposerTempFiles()).deletedFiles).toBe(0);
    expect(fs.files.has(png)).toBe(true);
  });

  it("copies a draft's picked photo out of the cache so the stale sweep cannot remove its only copy", async () => {
    const png = put("file:///cache/ImagePicker/review.png", PNG_BASE64);
    pickedAssets([{ uri: png, type: "image", mimeType: "image/png", fileName: "review.png" }]);

    const { images, error } = await pickComposerDraftImages({ existingCount: 0 });

    expect(error).toBeNull();
    expect(images).toHaveLength(1);
    const fileUri = images[0]?.fileUri;
    expect(fileUri).toMatch(/^file:\/\/\/documents\/t3-composer-attachments\//);
    expect(images[0]?.previewUri).toBe(fileUri);
    // The picker's cache copy is gone; a sweep two days later leaves the draft's file alone.
    expect(fs.files.has(png)).toBe(false);
    await sweepStaleComposerTempFiles({ now: Date.now() + 2 * COMPOSER_TEMP_FILE_MAX_AGE_MS });
    expect(fileUri !== undefined && fs.files.has(fileUri)).toBe(true);
  });

  it("deletes the document picker's cache copy and a scaled render of a picked document image", async () => {
    const copy = put("file:///cache/DocumentPicker/0A1B/report.txt", "cmVwb3J0");
    const screenshot = put("file:///cache/DocumentPicker/0A1C/screenshot.png", pngHeaderBase64(4000, 3000));
    picker.getDocumentAsync.mockResolvedValueOnce({
      canceled: false,
      assets: [
        { uri: copy, name: "report.txt", mimeType: "text/plain", size: 6 },
        { uri: screenshot, name: "screenshot.png", mimeType: "image/png", size: 33 },
      ],
    });

    const result = await pickComposerFiles({ existingCount: 0 });

    expect(result.error).toBeNull();
    expect(result.files[0]?.fileUri).toMatch(/^file:\/\/\/documents\//);
    const image = result.files[1];
    expect(image?.type).toBe("image");
    expect(image?.fileUri).toMatch(/^file:\/\/\/documents\/t3-composer-attachments\//);
    if (image?.type === "image") {
      expect(image.dataUrl).toBeUndefined();
      expect(image.previewUri).toBe(image.fileUri);
    }
    expect(fs.renders).toBe(1);
    expect(fs.files.has(copy)).toBe(false);
    expect(fs.files.has(screenshot)).toBe(false);
    // Only the owned copies in the documents folder are left; picker and manipulator temp files are deleted.
    expect([...fs.files.keys()]).toEqual([result.files[0]!.fileUri, image!.fileUri]);
  });

  it("deletes the render of a pasted screenshot it scaled, keeping only the owned documents file", async () => {
    clipboard.getImageAsync.mockResolvedValueOnce({
      data: `data:image/png;base64,${pngHeaderBase64(4000, 3000)}`,
    });

    const result = await pasteComposerClipboard({ existingCount: 0 });

    expect(result.images).toHaveLength(1);
    const [image] = result.images;
    expect(image?.dataUrl).toBeUndefined();
    expect(image?.fileUri).toMatch(/^file:\/\/\/documents\/t3-composer-attachments\//);
    expect(image?.previewUri).toBe(image?.fileUri);
    expect(fs.renders).toBeGreaterThan(0);
    expect([...fs.files.keys()]).toEqual([image!.fileUri]);
  });
});

describe("stale composer temp sweep", () => {
  it("waits for a running pick instead of deleting the copy it is importing, then sweeps after it", async () => {
    const now = Date.now();
    const leftover = put("file:///cache/ImageManipulator/leftover.png", PNG_BASE64, now - 3 * 24 * HOUR_MS);
    let openPicker!: () => void;
    picker.launchImageLibraryAsync.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          openPicker = () => resolve({ canceled: false, assets: [{ uri: copy, type: "image", mimeType: "image/png", fileName: "old.png" }] });
        }),
    );
    // The picker's copy keeps the photo's own two-day-old file time.
    const copy = put("file:///cache/ImagePicker/old.png", PNG_BASE64, now - 2 * 24 * HOUR_MS);
    const pick = pickComposerImages({ existingCount: 0 });
    await vi.waitFor(() => expect(openPicker).toBeTypeOf("function"));

    expect(await sweepStaleComposerTempFiles({ now })).toEqual({ deletedFiles: 0, deletedBytes: 0, deferred: true });
    expect(fs.files.has(copy)).toBe(true);
    expect(fs.files.has(leftover)).toBe(true);

    openPicker();
    const result = await pick;
    expect(result.error).toBeNull();
    expect(result.images.map((image) => image.previewUri)).toEqual([copy]);
    // The deferred sweep ran once the pick finished; the preview it handed out stays.
    await vi.waitFor(() => expect(fs.files.has(leftover)).toBe(false));
    expect(fs.files.has(copy)).toBe(true);
  });

  it("ages a copy from its creation when that is later than its modification", async () => {
    const now = Date.now();
    const copied = put("file:///cache/DocumentPicker/doc.pdf", PNG_BASE64, now - 30 * 24 * HOUR_MS, now - HOUR_MS);

    expect((await sweepStaleComposerTempFiles({ now })).deletedFiles).toBe(0);
    expect(fs.files.has(copied)).toBe(true);
  });

  it("previews a restored draft image from its bytes, not a picker file the sweep removed", () => {
    const dataUrl = `data:image/png;base64,${PNG_BASE64}`;
    const legacy = {
      id: "legacy",
      type: "image" as const,
      name: "a.png",
      mimeType: "image/png",
      sizeBytes: 8,
      dataUrl,
      previewUri: "file:///cache/ImagePicker/gone.png",
    };
    expect(composerAttachmentInlineUri(legacy)).toBe(dataUrl);
    expect(composerAttachmentInlineUri({ ...legacy, fileUri: "file:///documents/t3-composer-attachments/a.png" })).toBeUndefined();
  });

  it("deletes temp copies older than a day, empty folders, and nothing outside the temp folders", async () => {
    const now = Date.now();
    const old = now - 25 * HOUR_MS;
    const fresh = now - HOUR_MS;
    put("file:///cache/ImagePicker/old.jpg", PNG_BASE64, old);
    put("file:///cache/ImagePicker/fresh.jpg", PNG_BASE64, fresh);
    put("file:///cache/ImagePicker/unknown-age.jpg", PNG_BASE64, null);
    put("file:///cache/ImageManipulator/old.png", PNG_BASE64, old);
    put("file:///cache/DocumentPicker/9F/old.pdf", PNG_BASE64, old);
    put("file:///cache/t3-composer-previews/attachment.jpg", PNG_BASE64, old);
    put("file:///documents/t3-composer-attachments/draft.pdf", PNG_BASE64, old);
    put("file:///cache/goat-pen-media-cache/media.png", PNG_BASE64, old);

    const sweep = await sweepStaleComposerTempFiles({ now });

    expect(sweep.deletedFiles).toBe(4);
    expect([...fs.files.keys()].sort()).toEqual([
      "file:///cache/ImagePicker/fresh.jpg",
      "file:///cache/ImagePicker/unknown-age.jpg",
      "file:///cache/goat-pen-media-cache/media.png",
      "file:///documents/t3-composer-attachments/draft.pdf",
    ]);
    expect(new (await import("expo-file-system")).Directory("file:///cache/DocumentPicker/9F").exists).toBe(false);
  });

  it("recognises only files inside the temp folders of the app cache", () => {
    const cache = "file:///private/var/mobile/Containers/Data/Application/X/Library/Caches/";
    expect(isComposerTempCacheFileUri("file:///var/mobile/Containers/Data/Application/X/Library/Caches/ImagePicker/a.jpg", cache)).toBe(true);
    expect(isComposerTempCacheFileUri(`${cache}ImageManipulator/b.png`, cache)).toBe(true);
    expect(isComposerTempCacheFileUri(`${cache}ImagePicker`, cache)).toBe(false);
    expect(isComposerTempCacheFileUri(`${cache}ImagePicker/../Other/c.jpg`, cache)).toBe(false);
    expect(isComposerTempCacheFileUri(`${cache}goat-pen-media-cache/d.png`, cache)).toBe(false);
    expect(isComposerTempCacheFileUri("content://media/external/images/1", cache)).toBe(false);
  });
});
