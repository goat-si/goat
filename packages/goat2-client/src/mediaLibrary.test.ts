import { describe, expect, it } from "vitest";
import type { MediaLibraryItem } from "@goat2/contracts-rs";
import {
  balanceMasonryColumns,
  buildMediaLibraryQuery,
  mediaAspect,
  mediaItemMatchesFilter,
  mediaLibraryUrlsStale,
  mergeMediaLibraryItems,
} from "./mediaLibrary.ts";

function item(id: string, createdAtMs: number, extra: Partial<MediaLibraryItem> = {}): MediaLibraryItem {
  return {
    id, kind: "image", operation: "generate_image", origin: "studio", provider: "openai", model: "m", prompt: "p",
    mimeType: "image/png", sizeBytes: 1, sha256: "x", createdAtMs, saved: false, inputPath: "/x", fileName: "f.png",
    ...extra,
  };
}

describe("media library helpers", () => {
  it("builds the page query for each filter", () => {
    expect(buildMediaLibraryQuery({ filter: "all" })).toBe("");
    expect(buildMediaLibraryQuery({ filter: "images", limit: 60 })).toBe("?kind=image&limit=60");
    expect(buildMediaLibraryQuery({ filter: "videos", cursor: "17.ml_a b" })).toBe("?kind=video&cursor=17.ml_a%20b");
    expect(buildMediaLibraryQuery({ filter: "saved", limit: 500 })).toBe("?saved=true&limit=100");
  });

  it("matches filters", () => {
    expect(mediaItemMatchesFilter({ kind: "video", saved: false }, "images")).toBe(false);
    expect(mediaItemMatchesFilter({ kind: "video", saved: true }, "saved")).toBe(true);
    expect(mediaItemMatchesFilter({ kind: "image", saved: false }, "all")).toBe(true);
  });

  it("derives aspect from pixels, then ratio, else square", () => {
    expect(mediaAspect("1:1", 1600, 900)).toBeCloseTo(16 / 9);
    expect(mediaAspect("9:16")).toBeCloseTo(9 / 16);
    expect(mediaAspect("garbage")).toBe(1);
    expect(mediaAspect("100:1")).toBe(4);
  });

  it("balances masonry columns by height", () => {
    const tall = { id: "t", a: 0.5 };
    const wide = { id: "w", a: 2 };
    const cols = balanceMasonryColumns([tall, wide, wide, wide, wide], 2, (x) => x.a);
    expect(cols[0]?.map((x) => x.id)).toEqual(["t"]);
    expect(cols[1]?.map((x) => x.id)).toEqual(["w", "w", "w", "w"]);
    expect(balanceMasonryColumns([], 0, () => 1)).toEqual([[]]);
  });

  it("flags URLs close to expiry", () => {
    expect(mediaLibraryUrlsStale([{ urlsExpireAtMs: 10_000 }], 0, 5_000)).toBe(false);
    expect(mediaLibraryUrlsStale([{ urlsExpireAtMs: 10_000 }], 6_000, 5_000)).toBe(true);
    expect(mediaLibraryUrlsStale([{}], 6_000)).toBe(false);
  });

  it("merges pages newest first without duplicates", () => {
    const merged = mergeMediaLibraryItems([item("a", 1), item("b", 3)], [item("a", 1, { saved: true }), item("c", 2)]);
    expect(merged.map((x) => x.id)).toEqual(["b", "c", "a"]);
    expect(merged.find((x) => x.id === "a")?.saved).toBe(true);
  });
});
