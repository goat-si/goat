// mediaKind.ts: exact cases and a parity sweep against GOAT 1's packages/v1/shared/src/mediaPreview.ts.
import { mediaKindFromPath as v1MediaKindFromPath } from "@goat/shared/mediaPreview";
import { describe, expect, it } from "vitest";
import { mediaKindFromPath } from "./mediaKind";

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

  it("matches GOAT 1 over generated paths and URLs", () => {
    const prefixes = ["", " ", "<", "./", "C:\\dir\\", "/abs/dir/", "https://h.test/p/", "file:///x/", "//cdn/", "http://[bad/", "data:image/png;", "data:video/webm,", "data:text/plain,"];
    const names = ["a", "a.b", "pic%2E", "my%zz", ".hidden", "dir.d/name"];
    const extensions = ["", ".png", ".JPG", ".svg", ".heic", ".mp4", ".MOV", ".mkv", ".ts", ".mp3", ".Opus", ".webm", ".weba", ".webm-audio", ".txt", ".", ".p-g"];
    const suffixes = ["", ">", "?q=1", "#frag", " "];
    let compared = 0;
    for (const prefix of prefixes) for (const name of names) for (const extension of extensions) for (const suffix of suffixes) {
      const value = prefix + name + extension + suffix;
      expect(mediaKindFromPath(value), JSON.stringify(value)).toBe(v1MediaKindFromPath(value));
      compared++;
    }
    expect(compared).toBe(prefixes.length * names.length * extensions.length * suffixes.length);
  });
});
