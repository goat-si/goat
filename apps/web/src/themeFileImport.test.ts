// Imported theme files keep their CSS and pass it through the same strict [data-goat-theme-root] data-slot sanitizer
// that later shows it (GOAT 1 ThemeImportDialog.tsx:44-47 validateThemeCss @916b5ccc1b2): CSS the sanitizer refuses
// refuses the import, with images named as the reason when the CSS loads a resource.
import { describe, expect, it } from "vitest";
import { importThemeFiles, importThemeJson } from "./themeFileImport.ts";

const SIDEBAR_CSS = '[data-slot="sidebar"]{color:rgb(1, 2, 3)}';
const UNSUPPORTED_CSS = ".panel{color:rgb(9, 9, 9)}";
const RESOURCE_CSS = "[data-slot=\"sidebar\"]{background-color:url('/api/assets/bg.png')}";

function goat1File(css: unknown, extra: Record<string, unknown> = {}): string {
  return JSON.stringify({
    version: 1,
    name: "Harbor Night",
    appearance: "dark",
    colors: { canvas: "#0d1321", text: "#f0f4f8" },
    css,
    ...extra,
  });
}

function nativeFile(css: unknown, extra: Record<string, unknown> = {}): string {
  return JSON.stringify({ name: "Sand Dune", colors: { canvas: "#101010", text: "#f5f5f5" }, css, ...extra });
}

describe("theme file import keeps and checks theme CSS", () => {
  it("keeps the CSS of a GOAT 1 theme file", async () => {
    const result = await importThemeJson(goat1File(SIDEBAR_CSS));
    expect(result.ok && result.theme.css).toBe(SIDEBAR_CSS);
  });

  it("keeps the CSS of a GOAT 2 role JSON file", async () => {
    const result = await importThemeJson(nativeFile(SIDEBAR_CSS));
    expect(result.ok && [result.theme.id, result.theme.css]).toEqual(["custom-sand-dune", SIDEBAR_CSS]);
  });

  it("imports a file without CSS as before", async () => {
    const result = await importThemeJson(nativeFile(undefined));
    expect(result.ok && "css" in result.theme).toBe(false);
  });

  it("rejects malformed GOAT 2 role JSON instead of repairing it", async () => {
    const trailingComma =
      '{"name":"QA Trailing Comma","appearance":"dark","colors":{"canvas":"#000000","text":"#ffffff",},}';
    const unterminatedComment =
      '{"name":"QA Trailing Garbage","appearance":"dark","colors":{"canvas":"#000000","text":"#ffffff"}} /* unterminated';

    for (const raw of [trailingComma, unterminatedComment]) {
      const result = await importThemeJson(raw);
      expect(!result.ok && result.errorCode, raw.slice(0, 40)).toBe("invalid_json");
    }
  });

  it("keeps a deeply nested malformed file from aborting the rest of a batch", async () => {
    const deeplyNested = "[".repeat(10_000) + "0" + "]".repeat(10_000);
    const { themes, failures } = await importThemeFiles([
      { name: "nested.json", text: deeplyNested },
      { name: "good.json", text: nativeFile(undefined) },
    ]);

    expect(themes.map((theme) => theme.id)).toEqual(["custom-sand-dune"]);
    expect(failures.map((failure) => [failure.name, failure.errorCode])).toEqual([
      ["nested.json", "invalid_json"],
    ]);
  });

  it("refuses a file whose CSS the strict sanitizer refuses", async () => {
    for (const raw of [goat1File(UNSUPPORTED_CSS), nativeFile(UNSUPPORTED_CSS), nativeFile("@keyframes spin{}")]) {
      const result = await importThemeJson(raw);
      expect(!result.ok && result.errorCode).toBe("css_invalid");
    }
  });

  it("names images as the reason when the CSS loads a resource", async () => {
    const result = await importThemeJson(goat1File(RESOURCE_CSS));
    expect(!result.ok && result.errorCode).toBe("css_resource");
  });

  it("refuses CSS that is not a string or is too large", async () => {
    for (const raw of [nativeFile(42), nativeFile({ color: "red" }), nativeFile("a".repeat(70_000))]) {
      const result = await importThemeJson(raw);
      expect(!result.ok && result.errorCode, raw.slice(0, 60)).toBe("css_invalid");
    }
  });

  it("never takes a built-in palette id, so imported CSS cannot land on a built-in palette", async () => {
    const native = await importThemeJson(nativeFile(SIDEBAR_CSS, { id: "ocean" }));
    expect(native.ok && native.theme.id).toBe("custom-ocean");
    const goat1 = await importThemeJson(goat1File(SIDEBAR_CSS, { id: "ocean" }));
    expect(!goat1.ok && goat1.errorCode).toBe("unreadable_theme");
  });

  it("imports the good files of a batch with their CSS and names the file whose CSS is refused", async () => {
    const { themes, failures } = await importThemeFiles([
      { name: "harbor.json", text: goat1File(SIDEBAR_CSS) },
      { name: "panel.json", text: goat1File(UNSUPPORTED_CSS, { name: "Panel" }) },
      { name: "images.json", text: nativeFile(RESOURCE_CSS, { name: "Images" }) },
    ]);
    expect(themes.map((theme) => [theme.id, theme.css])).toEqual([["custom-harbor-night", SIDEBAR_CSS]]);
    expect(failures.map((failure) => [failure.name, failure.errorCode])).toEqual([
      ["panel.json", "css_invalid"],
      ["images.json", "css_resource"],
    ]);
  });
});
