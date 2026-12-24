import { describe, expect, it } from "vitest";
import { buildVisibleToastLayout, resolveToastOverflow } from "../components/ui/toast.logic";
import { resolveToastPlacement, type ToastBox, type ToastSurroundings } from "./toastPlacement";

const box = (left: number, top: number, right: number, bottom: number): ToastBox => ({ left, top, right, bottom });
const around = (over: Partial<ToastSurroundings>): ToastSurroundings => ({
  viewport: { width: 1440, height: 900 },
  column: box(280, 40, 1440, 900),
  strips: [],
  cards: [],
  composers: [],
  ...over,
});
const small = { viewport: { width: 1024, height: 768 } };

describe("resolveToastPlacement", () => {
  it("keeps one place in the column whether the details card is open or closed", () => {
    const composers = [box(330, 803, 1115, 879)];
    const closed = resolveToastPlacement(around({ composers }));
    expect(closed).toEqual({ left: 292, top: 52, width: 360, room: 739 });
    expect(resolveToastPlacement(around({ composers, cards: [box(1148, 53, 1428, 397)] }))).toEqual(closed);
  });

  it("leaves the card's lane free beside a right panel, before the card opens", () => {
    const column = box(280, 40, 900, 900);
    const closed = resolveToastPlacement(around({ column }));
    expect(closed.left + closed.width).toBeLessThanOrEqual(608 - 12);
    expect(resolveToastPlacement(around({ column, cards: [box(608, 48, 888, 392)] }))).toEqual(closed);
  });

  it("goes below the card in a column too narrow for both", () => {
    const column = box(280, 40, 640, 768);
    const composers = [box(298, 671, 623, 747)];
    expect(resolveToastPlacement(around({ ...small, column, composers }))).toMatchObject({ top: 52, width: 336 });
    expect(
      resolveToastPlacement(around({ ...small, column, composers, cards: [box(348, 48, 628, 392)] })),
    ).toEqual({ left: 292, top: 404, width: 336, room: 255 });
  });

  it("uses the right panel when a card reaches the composer", () => {
    const column = box(280, 40, 640, 768);
    const composers = [box(298, 671, 623, 747)];
    const placement = resolveToastPlacement(
      around({ ...small, column, composers, cards: [box(348, 48, 628, 660)] }),
    );
    expect(placement).toEqual({ left: 652, top: 52, width: 360, room: 704 });
  });

  it("starts below a tab strip and ends above a tall composer", () => {
    expect(
      resolveToastPlacement(
        around({
          ...small,
          column: box(281, 41, 1024, 768),
          strips: [box(282, 42, 1024, 78)],
          composers: [box(307, 341, 999, 747)],
        }),
      ),
    ).toEqual({ left: 293, top: 90, width: 360, room: 239 });
  });

  it("ignores tabs that sit inside the page or were scrolled away", () => {
    for (const strip of [box(320, 300, 700, 334), box(320, -60, 700, -26)])
      expect(resolveToastPlacement(around({ strips: [strip] })).top).toBe(52);
  });
});

describe("resolveToastOverflow", () => {
  const layout = (...heights: number[]) =>
    buildVisibleToastLayout(heights.map((height, index) => ({ height, limited: index > 2 })));

  it("counts the gaps between toasts and leaves out toasts over the limit", () => {
    expect(resolveToastOverflow(layout(100, 100, 100), 324)).toBeNull();
    expect(resolveToastOverflow(layout(100, 100, 100), 323)).toBe("expanded");
    expect(resolveToastOverflow(layout(100, 100, 100, 400), 324)).toBeNull();
  });

  it("scrolls the closed stack when the front toast alone is too tall", () => {
    expect(resolveToastOverflow(layout(300), 299)).toBe("always");
    expect(resolveToastOverflow(layout(280, 50), 291)).toBe("always");
    expect(resolveToastOverflow(layout(), 0)).toBeNull();
  });
});
