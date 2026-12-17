// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { AnchoredPopup, type AnchoredPopupPlacement } from "./AnchoredPopup.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it.each([
  { preferred: "bottom", y: 540, height: 180, side: "top", room: 526 },
  { preferred: "top", y: 40, height: 180, side: "bottom", room: 516 },
  { preferred: "bottom", y: 400, height: 156, side: "bottom", room: 156 },
  { preferred: "bottom", y: 320, height: 500, side: "top", room: 306 },
  { preferred: "top", y: 285, height: 500, side: "top", room: 271 },
] as const)("places a $height high popup preferring $preferred at y=$y", ({ preferred, y, height, side, room }) => {
  vi.stubGlobal("innerHeight", 600);
  vi.spyOn(document.documentElement, "clientWidth", "get").mockReturnValue(800);
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(200);
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(height);
  const target = document.createElement("button");
  vi.spyOn(target, "getBoundingClientRect").mockReturnValue(new DOMRect(740, y, 30, 30));
  const root = createRoot(document.createElement("div"));
  const placement: AnchoredPopupPlacement = { side: preferred, gap: 6, align: "start" };
  try {
    act(() => root.render(<AnchoredPopup anchor={{ current: target }} placement={placement}>Menu</AnchoredPopup>));
    const popup = document.querySelector<HTMLElement>("[data-goat2-popup]")!;
    expect(popup.dataset.goat2PopupSide).toBe(side);
    expect(popup.style.left).toBe("592px");
    expect(popup.style.maxHeight).toBe(`${room}px`);
    expect(popup.style[side === "top" ? "bottom" : "top"]).toBe(`${side === "top" ? 600 - y + 6 : y + 36}px`);
  } finally {
    act(() => root.unmount());
  }
});
