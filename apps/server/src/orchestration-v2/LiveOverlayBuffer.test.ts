import { describe, expect, it } from "vite-plus/test";
import { LiveOverlayBuffer } from "./LiveOverlayBuffer.ts";

describe("live overlay subscriber buffer", () => {
  it("coalesces pending updates by entity and preserves other entities", () => {
    const buffer = new LiveOverlayBuffer<{ key: string; text: string }>();
    buffer.offer("a", { key: "a", text: "old" });
    buffer.offer("b", { key: "b", text: "other" });
    buffer.offer("a", { key: "a", text: "new" });
    expect(buffer.take()).toEqual({ key: "a", text: "new" });
    expect(buffer.take()).toEqual({ key: "b", text: "other" });
    expect(buffer.take()).toBeUndefined();
  });

  it("resets and permanently closes after more than 64 pending entities", () => {
    const buffer = new LiveOverlayBuffer<{ id: number }>();
    for (let id = 0; id < 64; id++) expect(buffer.offer(String(id), { id })).toBe(true);
    expect(buffer.offer("64", { id: 64 })).toBe(false);
    expect(buffer.take()).toEqual("reset");
    expect(buffer.offer("new", { id: 1 })).toBe(false);
    expect(buffer.take()).toBeUndefined();
  });

  it("accounts for UTF-8 bytes and replacement when enforcing one MiB", () => {
    const buffer = new LiveOverlayBuffer<{ text: string }>();
    expect(buffer.offer("a", { text: "x".repeat(800_000) })).toBe(true);
    expect(buffer.offer("a", { text: "x" })).toBe(true);
    expect(buffer.offer("b", { text: "é".repeat(524_288) })).toBe(false);
    expect(buffer.take()).toEqual("reset");
  });
});
