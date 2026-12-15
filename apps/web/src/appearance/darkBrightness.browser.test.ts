import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { afterEach, expect, it } from "vitest";
import { __resetAppearancePrefsForTests, initializeAppearance } from "../hooks/useAppearancePrefs.ts";
import { __resetThemeStoreForTests, setTheme } from "../hooks/useTheme.ts";

const key = "goat2:dark-brightness";
const root = document.documentElement;
const boundary = document.createElement("div");
boundary.setAttribute("data-v1", "");

afterEach(() => {
  boundary.remove();
  __resetAppearancePrefsForTests();
  __resetThemeStoreForTests();
  localStorage.clear();
});

// Rasterize CSS colors (including color-mix) into the same sRGB space as the display.
const canvas = document.createElement("canvas");
canvas.width = canvas.height = 1;
const ctx = canvas.getContext("2d", { willReadFrequently: true })!;
function color(token: string, element = root, over?: number[]) {
  const value = getComputedStyle(element).getPropertyValue(token).trim();
  expect(CSS.supports("color", value), token).toBe(true);
  ctx.clearRect(0, 0, 1, 1);
  if (over) {
    ctx.fillStyle = "rgb(" + over.join(" ") + ")";
    ctx.fillRect(0, 0, 1, 1);
  }
  ctx.fillStyle = value;
  ctx.fillRect(0, 0, 1, 1);
  const [r, g, b, alpha] = ctx.getImageData(0, 0, 1, 1).data;
  expect(alpha, token).toBe(255);
  return [r!, g!, b!];
}

function luminance(rgb: number[]) {
  const linear = rgb.map((byte) => {
    const c = byte / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * linear[0]! + 0.7152 * linear[1]! + 0.0722 * linear[2]!;
}

it("keeps the original dark ladder at zero and separates shell, sidebar, chat and cards at every lift", () => {
  document.body.append(boundary);
  localStorage.setItem("goat2:theme", "dark");
  initializeAppearance();
  const ladder = () => ["--surface-shell", "--surface-sidebar", "--surface-well", "--surface-bevel-inner",
    "--surface-popover", "--goat2-bot-bubble-user"].map((name) => color(name));
  expect(ladder()).toEqual([[14, 17, 23], [17, 21, 28], [23, 27, 34], [31, 37, 47], [39, 45, 56], [47, 53, 64]]);
  let previous = ladder().map(luminance);
  for (let level = 1; level <= 100; level++) {
    localStorage.setItem(key, String(level));
    window.dispatchEvent(new StorageEvent("storage", { key, newValue: String(level) }));
    const steps = ladder();
    const current = steps.map(luminance);
    current.forEach((lum, i) => {
      expect(lum).toBeGreaterThanOrEqual(previous[i]!);
      if (i) expect(lum).toBeGreaterThan(current[i - 1]!);
    });
    previous = current;
    expect(color("--background", boundary)).toEqual(steps[2]);
    expect(color("--card", boundary)).toEqual(steps[3]);
    expect(color("--goat2-composer")).toEqual(steps[3]);
    expect(color("--surface-code-well")).toEqual([31, 37, 47]);
    expect((luminance(color("--fg-faint")) + 0.05) / (current[3]! + 0.05)).toBeGreaterThanOrEqual(4.5);
    expect(color("--goat2-sidebar")).toEqual(steps[1]);
    expect(color("--muted-foreground", boundary)).toEqual(color("--fg-muted"));
    for (const token of ["--fg-primary", "--fg-muted", "--goat2-muted", "--goat2-input-border", "--border-strong"]) {
      const ratio = (luminance(color(token, root, steps[5])) + 0.05) / (current[5]! + 0.05);
      expect(ratio, token + " at " + level).toBeGreaterThanOrEqual(token.includes("border") ? 3 : 4.5);
    }
  }
  expect(ladder()).toEqual([[34, 37, 43], [41, 45, 52], [50, 54, 62], [61, 66, 75], [70, 75, 85], [80, 85, 95]]);
  root.setAttribute("data-high-contrast", "true");
  expect((luminance(color("--input", boundary, ladder()[5])) + 0.05) / (previous[5]! + 0.05)).toBeGreaterThanOrEqual(3);
  localStorage.clear();
  window.dispatchEvent(new StorageEvent("storage"));
  expect(root.dataset.darkBrightness).toBeUndefined();
  // Storage clear also resets the mode to System. Select dark again to check its default.
  setTheme("dark");
  expect(color("--surface-well")).toEqual([23, 27, 34]);
});
