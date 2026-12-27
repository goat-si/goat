import { describe, expect, it } from "vitest";
import { videoMimeType } from "./video.ts";

describe("videoMimeType", () => {
  it("recognizes a saved video with a generic picker MIME type", () => {
    expect(videoMimeType({ name: "Recording.MOV", mimeType: "application/octet-stream" })).toBe("video/quicktime");
  });

  it("keeps an explicit video MIME type authoritative and removes parameters", () => {
    expect(videoMimeType({ name: "recording.mp4", mimeType: " VIDEO/WebM; codecs=vp9 " })).toBe("video/webm");
  });

  it("does not treat a TypeScript file the OS labels as MPEG transport stream as video", () => {
    expect(videoMimeType({ name: "clamp.ts", mimeType: "video/mp2t" })).toBeNull();
    expect(videoMimeType({ name: "clamp.ts", mimeType: "video/vnd.dlna.mpeg-tts" })).toBeNull();
  });

  it("maps every known extension when the MIME type is empty or generic", () => {
    const expected: Record<string, string> = {
      avi: "video/x-msvideo",
      m4v: "video/mp4",
      mkv: "video/x-matroska",
      mov: "video/quicktime",
      mp4: "video/mp4",
      ogv: "video/ogg",
      webm: "video/webm",
    };
    for (const [extension, mimeType] of Object.entries(expected)) {
      expect(videoMimeType({ name: `clip.${extension}`, mimeType: "" })).toBe(mimeType);
      expect(videoMimeType({ name: `CLIP.${extension.toUpperCase()}`, mimeType: "binary/octet-stream" })).toBe(
        mimeType,
      );
    }
  });

  it("lets a specific non-video MIME type win over a video extension", () => {
    expect(videoMimeType({ name: "clip.mp4", mimeType: "image/png" })).toBeNull();
    expect(videoMimeType({ name: "clip.mp4", mimeType: "text/plain; charset=utf-8" })).toBeNull();
  });

  it("reads only the last extension and needs a dot", () => {
    expect(videoMimeType({ name: "clip.mp4.txt", mimeType: "" })).toBeNull();
    expect(videoMimeType({ name: "notes.txt.mov", mimeType: "" })).toBe("video/quicktime");
    expect(videoMimeType({ name: "mp4", mimeType: "" })).toBeNull();
    expect(videoMimeType({ name: "clip.", mimeType: "" })).toBeNull();
    expect(videoMimeType({ name: ".webm", mimeType: "" })).toBe("video/webm");
    expect(videoMimeType({ name: "clip.mp4 ", mimeType: "" })).toBeNull();
  });

  it("passes an unlisted video subtype through", () => {
    expect(videoMimeType({ name: "clip.bin", mimeType: "video/x-flv" })).toBe("video/x-flv");
    expect(videoMimeType({ name: "clip", mimeType: "video/" })).toBe("video/");
  });
});
