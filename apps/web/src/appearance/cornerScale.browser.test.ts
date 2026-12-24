// The person's corner setting moves every step of the corner scale (DESIGN.md §2.3), inside a lifted screen too.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { afterEach, expect, it } from "vitest";

const STEPS = ["mark", "control", "row", "menu", "card", "bubble", "composer"] as const;

afterEach(() => {
  document.documentElement.removeAttribute("data-corner-radius");
  document.body.replaceChildren();
});

function corners(setting: "sharp" | "soft" | null): number[] {
  if (setting === null) document.documentElement.removeAttribute("data-corner-radius");
  else document.documentElement.setAttribute("data-corner-radius", setting);
  const screen = document.createElement("div");
  screen.dataset.v1 = "";
  document.body.append(screen);
  return STEPS.map((step) => {
    const node = document.createElement("div");
    node.style.borderRadius = "var(--radius-" + step + ")";
    screen.append(node);
    return parseFloat(getComputedStyle(node).borderTopLeftRadius);
  });
}

it("moves every step with the sharp and soft corner setting", () => {
  expect(corners(null)).toEqual([6, 10, 12, 14, 16, 18, 20]);
  expect(corners("sharp")).toEqual([2, 4, 6, 6, 8, 12, 6]);
  expect(corners("soft")).toEqual([8, 12, 14, 16, 20, 22, 24]);
});
