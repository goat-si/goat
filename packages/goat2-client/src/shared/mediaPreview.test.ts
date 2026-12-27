import { describe, expect, it } from "vitest";
import { mediaKindFromPath } from "./mediaPreview.ts";

describe("mediaKindFromPath", () => {
  it("classifies data URLs, URLs and paths by MIME type or extension", () => {
    expect(mediaKindFromPath("data:image/PNG;base64,AA")).toBe("image");
    expect(mediaKindFromPath("data:audio/ogg,AA")).toBe("audio");
    expect(mediaKindFromPath("https://x.test/a/clip.MP4?x=1#t")).toBe("video");
    expect(mediaKindFromPath("<./song name.mp3>")).toBe("audio");
    expect(mediaKindFromPath("pic%2Ejpg")).toBe("image");
    expect(mediaKindFromPath("notes.txt")).toBeNull();
    expect(mediaKindFromPath("noextension")).toBeNull();
    expect(mediaKindFromPath("https://[bad")).toBeNull();
  });

  it.each([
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
