import { describe, expect, it } from "vitest";
import { createPictureLedger, MAX_PAGE_PICTURE_BYTES, MAX_PAGE_PICTURES, MAX_PICTURE_PIXELS } from "./hangulPictures";

function ledger() {
  const released: string[] = [];
  return { released, pictures: createPictureLedger<string>((key) => released.push(key)) };
}

describe("createPictureLedger", () => {
  it("keeps the pictures of two pages apart", () => {
    const { released, pictures } = ledger();
    pictures.begin(0, 1);
    expect(pictures.claim(0, "a", "on page 1", 100, 10)).toBe(true);
    pictures.begin(1, 1);
    expect(pictures.claim(1, "b", "on page 2", 100, 10)).toBe(true);
    expect([pictures.placement("a"), pictures.placement("b")]).toEqual(["on page 1", "on page 2"]);
    pictures.finish(1);
    expect(released).toEqual(["b"]);
    expect(pictures.placement("a")).toBe("on page 1");
    expect(pictures.limited()).toBe(false);
  });

  it("releases a picture two pages share only after both are done", () => {
    const { released, pictures } = ledger();
    for (const page of [0, 1]) {
      pictures.begin(page, 1);
      pictures.claim(page, "logo", "corner", 100, 10);
    }
    pictures.finish(0);
    expect(released).toEqual([]);
    pictures.finish(1);
    expect(released).toEqual(["logo"]);
  });

  it("never holds more pixels than the budget, and lets the page being painted go first", () => {
    const { released, pictures } = ledger();
    pictures.begin(0, 1);
    expect(pictures.claim(0, "old", "", MAX_PICTURE_PIXELS / 2, 10)).toBe(true);
    pictures.begin(1, 1);
    expect(pictures.claim(1, "new", "", MAX_PICTURE_PIXELS / 2 + 1, 10)).toBe(true);
    expect(released).toEqual(["old"]);
    expect(pictures.limited()).toBe(false);
    expect(pictures.claim(1, "too much", "", MAX_PICTURE_PIXELS / 2, 10)).toBe(false);
    expect(pictures.pixelsInUse()).toBeLessThanOrEqual(MAX_PICTURE_PIXELS);
    expect(pictures.limited()).toBe(true);
  });

  it("limits how many pictures and bytes one page decodes", () => {
    const { pictures } = ledger();
    pictures.begin(0, 1);
    const taken = Array.from({ length: MAX_PAGE_PICTURES + 5 }, (_, index) => pictures.claim(0, String(index), "", 1, 1));
    expect(taken.filter(Boolean)).toHaveLength(MAX_PAGE_PICTURES);
    pictures.begin(1, 1);
    expect(pictures.claim(1, "heavy", "", 1, MAX_PAGE_PICTURE_BYTES + 1)).toBe(false);
  });

  it("drops the pictures of the earlier size when a page is painted at another one", () => {
    const { released, pictures } = ledger();
    pictures.begin(0, 1);
    pictures.claim(0, "small", "", 100, 10);
    pictures.begin(0, 2);
    expect(released).toEqual(["small"]);
    expect(pictures.pixelsInUse()).toBe(0);
  });
});
