import { describe, expect, it } from "vitest";
import { audioMimeType } from "./audio.ts";

describe("audioMimeType", () => {
  it("normalizes allowlisted explicit audio MIME types and parameters", () => {
    expect(audioMimeType({ name: "voice.bin", mimeType: " AUDIO/X-WAV; charset=binary " })).toBe("audio/wav");
    expect(audioMimeType({ name: "clip.bin", mimeType: "audio/wave" })).toBe("audio/wav");
    expect(audioMimeType({ name: "clip.bin", mimeType: "audio/mp3" })).toBe("audio/mpeg");
    expect(audioMimeType({ name: "clip.bin", mimeType: "audio/x-m4a" })).toBe("audio/mp4");
    expect(audioMimeType({ name: "clip.bin", mimeType: "audio/m4a" })).toBe("audio/mp4");
    expect(audioMimeType({ name: "clip.bin", mimeType: "audio/opus" })).toBe("audio/ogg");
    expect(audioMimeType({ name: "clip.bin", mimeType: "audio/x-flac" })).toBe("audio/flac");
    expect(audioMimeType({ name: "clip.bin", mimeType: "audio/x-aac" })).toBe("audio/aac");
    expect(audioMimeType({ name: "clip.bin", mimeType: "audio/webm; codecs=opus" })).toBe("audio/webm");
  });

  it("rejects non-allowlisted audio/* subtypes such as macOS go.mod audio/x-mod", () => {
    expect(audioMimeType({ name: "go.mod", mimeType: "audio/x-mod" })).toBeNull();
    expect(audioMimeType({ name: "song.mid", mimeType: "audio/midi" })).toBeNull();
  });

  it("infers canonical audio MIME from extension only on empty or generic binary MIME", () => {
    for (const [ext, expected] of [
      ["wav", "audio/wav"],
      ["mp3", "audio/mpeg"],
      ["m4a", "audio/mp4"],
      ["weba", "audio/webm"],
      ["ogg", "audio/ogg"],
      ["oga", "audio/ogg"],
      ["opus", "audio/ogg"],
      ["flac", "audio/flac"],
      ["aac", "audio/aac"],
      ["aiff", "audio/aiff"],
    ] as const) {
      expect(audioMimeType({ name: `clip.${ext}`, mimeType: "" })).toBe(expected);
      expect(audioMimeType({ name: `CLIP.${ext.toUpperCase()}`, mimeType: "application/octet-stream" })).toBe(
        expected,
      );
    }
    // Generic-MIME .webm stays video rather than being stolen by audio.
    expect(audioMimeType({ name: "screen.webm", mimeType: "" })).toBeNull();
    expect(audioMimeType({ name: "screen.webm", mimeType: "application/octet-stream" })).toBeNull();
    // Explicit non-generic MIME is not overridden by extension.
    expect(audioMimeType({ name: "clip.mp3", mimeType: "text/plain" })).toBeNull();
  });
});
