// videoMime.ts: GOAT 1's cases (packages/v1/shared/src/video.test.ts), the extension and generic-MIME rules, and
// a parity sweep comparing the local copy with the GOAT 1 module over the names and MIME types below.
import { GENERIC_MIME_TYPES } from "@goat/shared/image";
import * as v1 from "@goat/shared/video";
import { describe, expect, it } from "vitest";
import { videoMimeType } from "./videoMime";

describe("videoMimeType", () => {
  it("recognizes a saved video with a generic picker MIME type (GOAT 1 case)", () => {
    expect(videoMimeType({ name: "Recording.MOV", mimeType: "application/octet-stream" })).toBe("video/quicktime");
  });

  it("keeps an explicit video MIME type authoritative and removes parameters (GOAT 1 case)", () => {
    expect(videoMimeType({ name: "recording.mp4", mimeType: " VIDEO/WebM; codecs=vp9 " })).toBe("video/webm");
  });

  it("does not treat a TypeScript file the OS labels as MPEG transport stream as video (GOAT 1 case)", () => {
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

const NAMES = [
  "",
  "clip",
  "clip.",
  ".webm",
  "clip.mp4",
  "CLIP.MP4",
  "clip.Mov",
  "clip.m4v",
  "clip.mkv",
  "clip.avi",
  "clip.ogv",
  "clip.webm",
  "clip.ts",
  "clip.mpeg",
  "clip.mp4.txt",
  "notes.txt.mov",
  "clip.mp4 ",
  "dir.d/clip",
  "영상.mov",
];
const MIME_TYPES = [
  "",
  " ",
  ";",
  "video/",
  "video/mp4",
  " VIDEO/WebM; codecs=vp9 ",
  "video/x-flv",
  "Video/MP2T",
  "video/vnd.dlna.mpeg-tts; x=1",
  "image/png",
  "text/plain; charset=utf-8",
  "audio/mp4",
  "application/OCTET-STREAM",
  ...GENERIC_MIME_TYPES,
];

describe("parity with the GOAT 1 module", () => {
  it("detects the same video type as GOAT 1 for every name and MIME type", () => {
    let compared = 0;
    for (const name of NAMES) {
      for (const mimeType of MIME_TYPES) {
        expect(videoMimeType({ name, mimeType }), JSON.stringify({ name, mimeType })).toBe(
          v1.videoMimeType({ name, mimeType }),
        );
        compared += 1;
      }
    }
    expect(compared).toBe(NAMES.length * MIME_TYPES.length);
  });

  it("covers every generic MIME type GOAT 1 knows, with and without a video extension", () => {
    expect(GENERIC_MIME_TYPES.size).toBe(5);
    for (const mimeType of GENERIC_MIME_TYPES) {
      for (const name of ["clip.mov", "clip.ts", "clip"]) {
        expect(videoMimeType({ name, mimeType })).toBe(v1.videoMimeType({ name, mimeType }));
      }
    }
  });
});
