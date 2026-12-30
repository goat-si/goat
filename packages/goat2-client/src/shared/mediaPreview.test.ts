import { describe, expect, it } from "vitest";
import { mediaKindFromPath } from "./mediaPreview.ts";

describe("mediaKindFromPath", () => {
  it.each([
    // Classify the decoded pathname only, ignoring query strings and fragments (#9023).
    ["https://example.com/download?name=recording.mp4", null],
    ["images%2Fresult%2Epng", "image"],
    ["images/result.png%23secret.txt", null],
    ["tone.webm-audio", "audio"],
    ["tone.webm", "video"],
    ["data.csv", null],
    ["report.pdf", null],
    ["report.docx", null],
    ["archive.zip", null],
    ["images/result.png%3Fsecret.txt", null],
    ["https://cdn.example/photo.HEIC?download=1", "image"],
    ["shots/a.PNG", "image"],
    ["shots/a.svg#icon", "image"],
    ["C:\\media\\clip.mov", "video"],
    ["file:///tmp/My%20Song.wav?download=1", "audio"],
    ["100%.png", "image"],
    ["archive.png.zip", null],
    [".png", "image"],
    ["folder.mp4/readme", null],
    ["", null],
  ])("reads %j as %s", (path, kind) => {
    expect(mediaKindFromPath(path)).toBe(kind);
  });
});
