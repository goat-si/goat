import { describe, expect, it } from "vitest";
import type { ImportedThemePalette } from "../../appearanceThemeImport.ts";
import { colorsOf, draftProblem, freeThemeId, indentLines, offsetAt, positionAt, startingTheme, themeToJson, withColor } from "./studioModel.ts";
import type { AppearancePaletteSnapshot } from "../../appearanceHostSync.ts";

const own: ImportedThemePalette = {
  id: "custom-own",
  label: "Own",
  appearance: "dark",
  colors: { canvas: "#101010", text: "#f0f0f0" },
  source: "native-json",
};
const state = (activePaletteId: string, customThemes: ReadonlyArray<ImportedThemePalette> = []) =>
  ({ activePaletteId, customThemes, environmentTheme: null }) as unknown as AppearancePaletteSnapshot;
const copy = (name: string) => `${name} copy`;

describe("the starting theme", () => {
  it("is the person's own theme on screen", () => {
    expect(startingTheme(state("custom-own", [own]), copy, "GOAT")).toBe(own);
  });

  it("is a readable copy of a palette GOAT owns, with both modes", () => {
    for (const id of ["default", "grove", "ocean"]) {
      const theme = startingTheme(state(id, [{ ...own, id: "custom-goat-copy" }]), copy, "GOAT");
      expect(theme.id).toMatch(/^custom-/);
      expect(theme.id).not.toBe("custom-goat-copy");
      expect(draftProblem(theme), id).toBeNull();
      expect(theme.variants?.light?.["canvas"]).not.toBe(theme.variants?.dark?.["canvas"]);
      expect(Object.values(theme.colors).filter((color) => color.startsWith("oklch"))).toEqual([]);
    }
  });

  it("never reuses an id", () => {
    expect(freeThemeId("My theme!", new Set(["custom-my-theme", "custom-my-theme-2"]))).toBe("custom-my-theme-3");
    expect(freeThemeId("테마", new Set())).toBe("custom-theme");
  });
});

describe("a draft", () => {
  it("changes one mode at a time", () => {
    const next = withColor(own, "light", "accent", "#ff0000");
    expect(colorsOf(next, "light")["accent"]).toBe("#ff0000");
    expect(colorsOf(next, "dark")["accent"]).not.toBe("#ff0000");
    expect(next.colors).toBe(own.colors);
    expect(withColor(own, "dark", "accent", "#00ff00").colors["accent"]).toBe("#00ff00");
  });

  it("names what keeps it from being shown", () => {
    expect(draftProblem(own)).toBeNull();
    expect(draftProblem({ ...own, label: " " })).toEqual({ kind: "name" });
    expect(draftProblem(withColor(own, "dark", "text", "#222222"))).toMatchObject({ kind: "contrast", mode: "dark" });
    expect(draftProblem({ ...own, css: ".chat-markdown { background: url(https://x.test/a.png) }" })).toMatchObject({
      kind: "css",
      problem: { code: "resource", line: 1 },
    });
  });

  it("shows as JSON without GOAT's own fields", () => {
    const json = JSON.parse(themeToJson({ ...own, marks: { shape: "pill" }, variantMarks: { light: { intensity: "off" } }, variants: { light: { canvas: "#fff" } } }));
    expect(json).toEqual({
      label: "Own",
      appearance: "dark",
      colors: own.colors,
      variants: { light: { canvas: "#fff", marks: { intensity: "off" } } },
      marks: { shape: "pill" },
    });
  });
});

describe("the editor", () => {
  const apply = (text: string, start: number, end: number, out: boolean) => {
    const edit = indentLines(text, start, end, out);
    return [text.slice(0, edit.from) + edit.insert + text.slice(edit.to), edit.start, edit.end];
  };
  it("indents at the caret, and every line of a selection", () => {
    expect(apply("ab", 1, 1, false)).toEqual(["a  b", 3, 3]);
    expect(apply("a\nb\nc", 0, 3, false)).toEqual(["  a\n  b\nc", 2, 7]);
    expect(apply("a\nb\n", 0, 2, false)).toEqual(["  a\nb\n", 2, 4]);
  });
  it("takes the indent back, never more than there is", () => {
    expect(apply("  a\n b\nc", 3, 8, true)).toEqual(["a\nb\nc", 1, 5]);
    expect(apply("    a", 5, 5, true)).toEqual(["  a", 3, 3]);
    expect(apply("a", 1, 1, true)).toEqual(["a", 1, 1]);
  });
  it("counts lines and columns from 1, both ways", () => {
    const text = "ab\ncde\n";
    expect(positionAt(text, 5)).toEqual({ line: 2, column: 3 });
    for (let at = 0; at <= text.length; at += 1) {
      const { line, column } = positionAt(text, at);
      expect(offsetAt(text, line, column)).toBe(at);
    }
  });
});
