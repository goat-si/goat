import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { PAGE_COLUMN } from "./projects/styles.tsx";

describe("Settings focus and layout", () => {
  it("keeps navigation focus visible over inline resets", () => {
    const css = readFileSync(new URL("./settingsChrome.css", import.meta.url), "utf8");
    const rule = css.match(/\[data-settings-nav\] \[data-settings-section\]:focus-visible,[\s\S]*?\{([^}]*)\}/)?.[1];
    expect(rule).toMatch(/outline:\s*2px solid var\(--goat2-focus-ring\)\s*!important/);
    expect(rule).toMatch(/outline-offset:\s*-1px\s*!important/);
  });

  it("reduces project column side padding on narrow viewports", () => {
    expect(PAGE_COLUMN.padding).toBe("28px min(28px, 5vw) 48px");
  });

  it("keeps route/tab entrance transitions transform-safe for fixed dialogs and respects reduced motion", () => {
    const css = readFileSync(new URL("./settingsChrome.css", import.meta.url), "utf8");
    const keyframes = css.match(/@keyframes settings-panel-enter\s*\{[\s\S]*?\n\}/)?.[0] ?? "";
    expect(keyframes).toContain("transform: none");
    expect(css).toContain("animation: settings-panel-enter 160ms cubic-bezier(0.22, 1, 0.36, 1) backwards;");
    expect(css).not.toMatch(/settings-panel-enter[^;]*\b(forwards|both)\b/);
    expect(css).toMatch(/@media\s*\(prefers-reduced-motion:\s*reduce\)[\s\S]*?\[data-settings-route-view\][\s\S]*?animation:\s*none/);
    expect(css).toContain("[data-settings-search-mark]");
    expect(css).toContain("[data-settings-drilldown-row]");
  });
});
