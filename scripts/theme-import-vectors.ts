// Golden vectors for the Rust VS Code theme importer (crates/goat2-host-assets/src/appearance/vscode_import.rs):
// what the web client's converter makes of each theme. Run it again when apps/web/src/vscodeThemeImport.ts or
// themePalette.ts changes:
//   cd apps/web && bun ../../scripts/theme-import-vectors.ts
import { writeFileSync } from "node:fs";
import { importedThemeFromDefinition } from "../apps/web/src/themeFileImport.ts";
import { parseVsCodeThemeFile } from "../apps/web/src/vscodeThemeImport.ts";

const KEYS = [
  "editor.background", "editor.foreground", "foreground", "focusBorder", "button.background", "button.foreground",
  "textLink.foreground", "activityBarBadge.background", "editorWidget.background", "dropdown.background",
  "menu.background", "panel.border", "input.background", "input.border", "input.placeholderForeground",
  "editorError.foreground", "editorWarning.foreground", "descriptionForeground", "list.activeSelectionBackground",
  "list.hoverBackground", "list.inactiveSelectionBackground", "textCodeBlock.background", "sideBar.background",
  "sideBar.foreground", "sideBar.border", "terminal.background", "terminal.foreground", "terminalCursor.foreground",
  "terminal.selectionBackground", "scrollbarSlider.background", "editor.findMatchBackground",
  "editor.findMatchHighlightBackground",
];

let state = 20261224;
function random(): number {
  state = (Math.imul(state, 1103515245) + 12345) >>> 0;
  return ((state >>> 8) & 0xffff) / 0x10000;
}
function hex(digits: number): string {
  let out = "#";
  for (let i = 0; i < digits; i += 1) out += Math.floor(random() * 16).toString(16);
  return out;
}

const themes: Array<Record<string, unknown>> = [
  { name: "minimal dark", colors: { "editor.background": "#1e1e1e" } },
  { name: "Minimal Light", type: "light", colors: { "editor.background": "#fff" } },
  { name: "ocean", type: "dark", colors: { "editor.background": "#0b1e2d", "focusBorder": "#3aa0ff80" } },
  { name: "한글 테마", colors: { "editor.background": "#fdf6e3", "editor.foreground": "#657b83" } },
  { displayName: "night-owl_light.v2", name: "x", type: "hc-light", colors: { "editor.background": "#f0f0f0" } },
  { name: "Gray", colors: { "editor.background": "#777777", "editor.foreground": "#808080", "button.background": "#777778" } },
  { name: "Black", type: "hc-black", colors: { "editor.background": "#000000", "contrastBorder": "#6fc3df", "editor.foreground": "#ffffff" } },
  { name: "Wide gamut", type: "dark", colors: { "editor.background": "color(display-p3 0.1 0.1 0.15)", "button.background": "color(display-p3 1 0.2 0.1 / 80%)", "sideBar.background": "color(srgb 10% 12% 14%)" } },
  { name: "A name that is much longer than the forty-eight units a label may have", colors: { "editor.background": "#282a36", "editor.foreground": "#f8f8f2", "button.background": "#44475a", "focusBorder": "#6272a4", "sideBar.background": "#21222c", "list.hoverBackground": "#44475a75", "terminal.background": "#282a36" } },
  { name: "Unreadable surface", type: "dark", colors: { "editor.background": "#101010", "editor.foreground": "#eeeeee", "editorWidget.background": "#e8e8e8", "textCodeBlock.background": "#dddddd" } },
];
for (let i = 0; i < 60; i += 1) {
  const colors: Record<string, string> = { "editor.background": hex(6) };
  for (const key of KEYS.slice(1)) {
    const pick = random();
    if (pick < 0.55) colors[key] = hex(6);
    else if (pick < 0.75) colors[key] = hex(8);
  }
  themes.push({ name: "Random " + i, ...(random() < 0.6 ? { type: random() < 0.5 ? "dark" : "light" } : {}), colors });
}

const vectors = themes.map((theme) => {
  const definition = parseVsCodeThemeFile(theme);
  const result = importedThemeFromDefinition(definition);
  if (!result.ok) throw new Error(definition.label + ": " + result.detail);
  const { id, label, appearance, colors } = result.theme;
  return { theme, expected: { id, label, appearance, colors } };
});
const target = new URL("../crates/goat2-host-assets/src/appearance/fixtures/vscode_theme_vectors.json", import.meta.url);
writeFileSync(target, "[\n" + vectors.map((v) => JSON.stringify(v)).join(",\n") + "\n]\n");
console.log(vectors.length + " vectors");
