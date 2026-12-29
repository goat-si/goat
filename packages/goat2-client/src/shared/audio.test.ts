import { describe, expect, it } from "vitest";
import { audioMimeType } from "./audio.ts";

describe("audioMimeType", () => {
  it("normalizes allowlisted explicit audio MIME types and parameters", () => {
    expect(audioMimeType({ name: "voice.bin", mimeType: " AUDIO/X-WAV; charset=binary " })).toBe("audio/wav");
    expect(audioMimeType({ name: "clip.bin", mimeType: "audio/webm; codecs=opus" })).toBe("audio/webm");
  });

  it("rejects non-allowlisted audio/* subtypes such as macOS go.mod audio/x-mod", () => {
    expect(audioMimeType({ name: "go.mod", mimeType: "audio/x-mod" })).toBeNull();
    expect(audioMimeType({ name: "song.mid", mimeType: "audio/midi" })).toBeNull();
  });

  it("infers canonical audio MIME from extension only on empty or generic binary MIME", () => {
    expect(audioMimeType({ name: "CLIP.MP3", mimeType: "application/octet-stream" })).toBe("audio/mpeg");
    expect(audioMimeType({ name: "clip.weba", mimeType: "" })).toBe("audio/webm");
    // Generic-MIME .webm stays video rather than being stolen by audio.
    expect(audioMimeType({ name: "screen.webm", mimeType: "" })).toBeNull();
    expect(audioMimeType({ name: "screen.webm", mimeType: "application/octet-stream" })).toBeNull();
    // Explicit non-generic MIME is not overridden by extension.
    expect(audioMimeType({ name: "clip.mp3", mimeType: "text/plain" })).toBeNull();
  });
});
