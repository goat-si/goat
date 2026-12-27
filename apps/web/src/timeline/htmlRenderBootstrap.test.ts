import { describe, expect, it } from "vitest";
import { goatVizBootstrapHtml, buildLiveVisualShellHtml } from "@goat2/client/runtime/shared/htmlRender";
import { GOAT_VIZ_CSP, GOAT_VIZ_HANDSHAKE_TYPE, htmlRenderTheme } from "@goat2/client/html-render";
import { GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "@goat2/client/theme-palettes";

const DEFAULT_PALETTES = { dark: GOAT_DARK_THEME_COLORS, light: GOAT_LIGHT_THEME_COLORS };
const GOAT_VIZ_BOOTSTRAP_HTML = goatVizBootstrapHtml(DEFAULT_PALETTES);

describe("Part 12 Visualize html.render bootstrap v2 (Clean-Slate)", () => {
  it("contains zero legacy t3-* or t3/ protocol identifiers", () => {
    expect(GOAT_VIZ_BOOTSTRAP_HTML).not.toMatch(/\bt3-/);
    expect(GOAT_VIZ_BOOTSTRAP_HTML).not.toMatch(/\bt3\//);
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain('id="goat-theme"');
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain(GOAT_VIZ_HANDSHAKE_TYPE);
  });

  it("includes mobile-first UI kit, touch-target guard, and zero GPU anti-patterns", () => {
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain(".viz-grid");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain(".card");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain(".viz-table-wrap");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain("pointer:coarse");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain("min-height:44px");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain("max(16px,1rem)");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).not.toContain("backdrop-filter");
    expect(GOAT_VIZ_BOOTSTRAP_HTML).not.toContain("will-change");
  });

  it("builds a complete opaque-origin srcdoc shell with strict zero-egress CSP and theme flags", () => {
    const darkShell = buildLiveVisualShellHtml(
      htmlRenderTheme(GOAT_DARK_THEME_COLORS, "dark", undefined, {
        highContrast: true,
        reducedMotion: true,
        fontScale: 1.2,
      }),
      DEFAULT_PALETTES,
    );
    expect(darkShell).toContain("<!doctype html>");
    expect(darkShell).toContain(`content="${GOAT_VIZ_CSP}"`);
    expect(darkShell).toContain('class="dark"');
    expect(darkShell).toContain('data-high-contrast="true"');
    expect(darkShell).toContain('data-reduced-motion="true"');
    expect(darkShell).toContain('<div id="goat-viz-root"></div>');

    const lightShell = buildLiveVisualShellHtml(htmlRenderTheme(GOAT_LIGHT_THEME_COLORS, "light"), DEFAULT_PALETTES);
    expect(lightShell).toContain('class="light"');
    expect(lightShell).toContain('data-theme="light"');
    expect(lightShell).not.toContain('data-high-contrast="true"');
  });
});
