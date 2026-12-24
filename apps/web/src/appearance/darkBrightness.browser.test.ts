import "../app.css";
import "../index.css";
import "../lift-entry.css";
import "../inbox/inbox.css";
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
  const ladder = () => ["--surface-shell", "--surface-sidebar", "--surface-well", "--surface-bevel-outer",
    "--surface-bevel-inner", "--surface-popover", "--goat2-bot-bubble-user"].map((name) => color(name));
  expect(ladder()).toEqual([[11, 11, 13], [16, 16, 19], [22, 23, 26], [36, 38, 44], [43, 46, 53], [54, 57, 64], [60, 62, 68]]);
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
    expect(color("--goat2-composer")).toEqual(steps[4]);
    expect(color("--surface-code-well")).toEqual([16, 17, 20]);
    expect((luminance(color("--fg-faint")) + 0.05) / (current[4]! + 0.05)).toBeGreaterThanOrEqual(4.5);
    // Danger text stays WCAG AA (>= 4.5:1) on the lifted popover at every brightness level.
    expect((luminance(color("--goat2-danger")) + 0.05) / (current[5]! + 0.05), "danger on popover at " + level).toBeGreaterThanOrEqual(4.5);
    // So does the label on a filled danger button, at rest and under the pointer.
    for (const fill of ["--danger-fill", "--danger-fill-hover"]) {
      const [low, high] = [luminance(color("--fg-on-danger")), luminance(color(fill))].sort((x, y) => x - y) as [number, number];
      expect((high + 0.05) / (low + 0.05), fill + " at " + level).toBeGreaterThanOrEqual(4.5);
    }
    // Lifted sidebar row states stay strictly ordered above the sidebar and well at every brightness level.
    const rowHover = luminance(color("--surface-row-hover"));
    const rowSelected = luminance(color("--surface-row-selected"));
    const rowActive = luminance(color("--surface-row-active"));
    expect(rowHover, "row-hover > sidebar at " + level).toBeGreaterThan(current[1]!);
    expect(rowSelected, "row-selected > row-hover at " + level).toBeGreaterThan(rowHover);
    expect(rowSelected, "row-selected > well at " + level).toBeGreaterThan(current[2]!);
    expect(rowActive, "row-active > row-selected at " + level).toBeGreaterThan(rowSelected);
    expect(color("--sidebar-row-hover", boundary)).toEqual(color("--surface-row-hover"));
    expect(color("--sidebar-row-selected", boundary)).toEqual(color("--surface-row-selected"));
    // One selected row in every list (DESIGN.md 2.3): the open row and the selected row share a fill.
    expect(color("--sidebar-row-active", boundary)).toEqual(color("--surface-row-selected"));
    expect(color("--goat2-sidebar")).toEqual(steps[1]);
    expect(color("--muted-foreground", boundary)).toEqual(color("--fg-muted"));
    for (const token of ["--fg-primary", "--fg-muted", "--goat2-muted", "--goat2-input-border", "--border-strong"]) {
      const ratio = (luminance(color(token, root, steps[6])) + 0.05) / (current[6]! + 0.05);
      expect(ratio, token + " at " + level).toBeGreaterThanOrEqual(token.includes("border") ? 3 : 4.5);
    }
  }
  expect(ladder()).toEqual([[31, 31, 33], [38, 38, 43], [47, 49, 54], [60, 63, 71], [68, 72, 81], [80, 84, 93], [87, 90, 99]]);
  root.setAttribute("data-high-contrast", "true");
  expect((luminance(color("--input", boundary, ladder()[6])) + 0.05) / (previous[6]! + 0.05)).toBeGreaterThanOrEqual(3);
  localStorage.clear();
  window.dispatchEvent(new StorageEvent("storage"));
  expect(root.dataset.darkBrightness).toBeUndefined();
  // Storage clear also resets the mode to System. Select dark again to check its default.
  setTheme("dark");
  expect(color("--surface-well")).toEqual([22, 23, 26]);
});

it("keeps the chosen option of an inbox card the most visible one at every dark brightness and in light", () => {
  document.body.append(boundary);
  const card = document.createElement("div");
  card.className = "goat2-inbox-card";
  card.innerHTML = '<button class="goat2-inbox-option" data-selected="false">Merge</button><button class="goat2-inbox-option" data-selected="true">Fix first</button>';
  boundary.append(card);
  const paint = (element: Element, floor?: number[]) => {
    ctx.clearRect(0, 0, 1, 1);
    for (const fill of [...(floor ? ["rgb(" + floor.join(" ") + ")"] : []), getComputedStyle(element).backgroundColor]) {
      ctx.fillStyle = fill;
      ctx.fillRect(0, 0, 1, 1);
    }
    return [...ctx.getImageData(0, 0, 1, 1).data].slice(0, 3);
  };
  const contrast = (a: number[], b: number[]) => {
    const [low, high] = [luminance(a), luminance(b)].sort((x, y) => x - y) as [number, number];
    return (high + 0.05) / (low + 0.05);
  };
  const check = (at: string) => {
    const floor = paint(card);
    const [rest, chosen] = [...card.children].map((option) => {
      for (const animation of option.getAnimations()) animation.finish();
      return contrast(paint(option, floor), floor);
    }) as [number, number];
    expect(chosen, at).toBeGreaterThanOrEqual(1.2);
    expect(chosen, at).toBeGreaterThan(rest + 0.1);
  };
  try {
    localStorage.setItem("goat2:theme", "dark");
    initializeAppearance();
    check("dark");
    for (const level of [1, 25, 50, 75, 100]) {
      localStorage.setItem(key, String(level));
      window.dispatchEvent(new StorageEvent("storage", { key, newValue: String(level) }));
      check("dark at " + level);
    }
    setTheme("light");
    check("light");
  } finally {
    card.remove();
  }
});

it("keeps removed-line counts readable on the details card and an open menu, and the second line of a chosen row on its card", () => {
  document.body.append(boundary);
  const probe = document.createElement("span");
  probe.className = "text-diff-deletion-foreground";
  boundary.append(probe);
  const ink = (over: number[]) => {
    ctx.fillStyle = "rgb(" + over.join(" ") + ")";
    ctx.fillRect(0, 0, 1, 1);
    ctx.fillStyle = getComputedStyle(probe).color;
    ctx.fillRect(0, 0, 1, 1);
    return [...ctx.getImageData(0, 0, 1, 1).data].slice(0, 3);
  };
  const contrast = (a: number[], b: number[]) => {
    const [low, high] = [luminance(a), luminance(b)].sort((x, y) => x - y) as [number, number];
    return (high + 0.05) / (low + 0.05);
  };
  const check = (at: string) => {
    for (const floor of ["--popover", "--card", "--surface-raised", "--background"]) {
      const surface = color(floor, boundary);
      expect(contrast(ink(surface), surface), at + " on " + floor).toBeGreaterThanOrEqual(4.5);
    }
    const chosen = color("--raised-row-selected", root, color("--surface-card"));
    expect(contrast(color("--fg-muted", root, chosen), chosen), at + " second line").toBeGreaterThanOrEqual(4.5);
  };
  localStorage.setItem("goat2:theme", "dark");
  initializeAppearance();
  check("dark");
  for (const level of [1, 25, 50, 75, 100]) {
    localStorage.setItem(key, String(level));
    window.dispatchEvent(new StorageEvent("storage", { key, newValue: String(level) }));
    check("dark at " + level);
  }
  setTheme("light");
  check("light");
  probe.remove();
});
