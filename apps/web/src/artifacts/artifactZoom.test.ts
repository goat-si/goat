import { describe, expect, it } from "vitest";
import { artifactZoomKey, artifactZooms, documentZoom } from "./artifactZoom.ts";

const level = (key: string) => artifactZooms.read(key).level;
const steps = (key: string, direction: "in" | "out", canvas: boolean, times = 20) => {
  for (let i = 0; i < times; i += 1) artifactZooms.step(key, direction, canvas);
};

describe("artifact zoom levels", () => {
  it("keeps one level per panel tab: the same artifact in another thread, or on another machine, has its own", () => {
    const a = artifactZoomKey("thread-1", "", "art_1");
    const others = [artifactZoomKey("thread-2", "", "art_1"), artifactZoomKey("thread-1", "node-9", "art_1"), artifactZoomKey("thread-1", "", "art_2")];
    artifactZooms.step(a, "in", false);
    expect(level(a)).toBe(1.1);
    for (const other of others) expect(level(other)).toBe(1);
  });

  it("steps a page between 50% and 200% and back to 100%", () => {
    const key = artifactZoomKey("page", "", "a");
    steps(key, "in", false);
    expect(level(key)).toBe(2);
    steps(key, "out", false);
    expect(level(key)).toBe(0.5);
    artifactZooms.step(key, "reset", false);
    expect(level(key)).toBe(1);
  });

  it("steps a drawing between 25% and 400%, and a level between stops to the nearest stop that way", () => {
    const key = artifactZoomKey("drawing", "", "a");
    artifactZooms.step(key, "in", false);
    artifactZooms.step(key, "in", true);
    expect(level(key)).toBe(1.25);
    artifactZooms.step(key, "reset", true);
    artifactZooms.step(key, "in", false);
    artifactZooms.step(key, "out", true);
    expect(level(key)).toBe(1);
    steps(key, "out", true);
    expect(level(key)).toBe(0.25);
    steps(key, "in", true);
    expect(level(key)).toBe(4);
  });

  it("shows a far zoomed drawing's source at a page's limit and steps on from what is shown", () => {
    const key = artifactZoomKey("source", "", "a");
    steps(key, "in", true);
    expect(documentZoom(level(key))).toBe(2);
    artifactZooms.step(key, "out", false);
    expect(level(key)).toBe(1.75);
  });

  it("tells its readers once per change, and counts a reset at 100% so a moved drawing goes back", () => {
    const key = artifactZoomKey("listen", "", "a");
    let calls = 0;
    const stop = artifactZooms.subscribe(() => { calls += 1; });
    artifactZooms.step(key, "reset", true);
    expect(artifactZooms.read(key).resets).toBe(1);
    steps(key, "in", false);
    const after = calls;
    artifactZooms.step(key, "in", false);
    expect(calls).toBe(after);
    stop();
    artifactZooms.step(key, "reset", false);
    expect(calls).toBe(after);
  });
});
