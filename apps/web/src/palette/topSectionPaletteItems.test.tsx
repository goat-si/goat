// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { readTopSections } from "../sidebar/topSections.ts";
import { topSectionPaletteItems } from "./topSectionPaletteItems.tsx";

const storageKey = "goat2:sidebar:top-sections:v1";
const store = (...folds: boolean[]) => localStorage.setItem(storageKey, JSON.stringify({ hideInProjects: false,
  sections: folds.map((collapsed, index) => ({ id: "s" + index, title: "S" + index, collapsed, members: [] })) }));
const folds = () => readTopSections().sections.map(section => section.collapsed);
const offered = () => topSectionPaletteItems().map(item => [item.value, item.title, item.shortcutCommand ?? null]);

beforeEach(() => {
  setWebLocaleForTest("en");
  document.body.innerHTML = '<div id="sidebar"><button data-top-toggle-all="collapse"></button></div>';
});
afterEach(() => {
  document.body.innerHTML = "";
  localStorage.clear();
  readTopSections();
});

// #7001: a partly folded list offers both directions; the shortcut shows on the one the key runs.
it("offers the directions that change something and runs them on every section", async () => {
  store(true, false, true);
  expect(offered()).toEqual([
    ["action:collapse-all-sections", "Collapse all sections", "sidebar.toggleSections"],
    ["action:expand-all-sections", "Expand all sections", null],
  ]);
  await topSectionPaletteItems()[1]!.run();
  expect(folds()).toEqual([false, false, false]);
  expect(offered().map(([value]) => value)).toEqual(["action:collapse-all-sections"]);
  await topSectionPaletteItems()[0]!.run();
  expect(folds()).toEqual([true, true, true]);
  expect(offered()).toEqual([["action:expand-all-sections", "Expand all sections", "sidebar.toggleSections"]]);
});

it("offers nothing while the sections are not on screen", () => {
  store(true, false);
  document.getElementById("sidebar")!.setAttribute("inert", "");
  expect(topSectionPaletteItems()).toEqual([]);
  document.body.innerHTML = "";
  expect(topSectionPaletteItems()).toEqual([]);
});
