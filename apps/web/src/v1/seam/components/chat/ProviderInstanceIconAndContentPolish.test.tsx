// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { ProviderDriverKind } from "@goat2/contracts";
import {
  goatVizBootstrapHtml,
  goatVizThemeMessage,
  htmlRenderTheme,
} from "@goat2/shared/htmlRender";
import {
  GOAT_DARK_THEME_COLORS,
  GOAT_LIGHT_THEME_COLORS,
} from "@goat2/shared/themePalettes";
import {
  GOAT_CONNECT_CLI_COMING_SOON_MESSAGE,
  GOAT_CONNECT_COMING_SOON,
} from "../../../../../../../packages/shared/src/goatConnect";
import { DIFF_SURFACE_THEME_UNSAFE_CSS, resolveDiffThemeName } from "../../../lib/diffRendering";
import { READABLE_LIGHT_THEME_NAME } from "../../../lib/readableSyntaxTheme";
import { ProjectIconBadge } from "../../../../settings/projects/ProjectIconBadge";
import { ProviderInstanceIcon, renderProviderGlyph } from "../../../components/chat/ProviderInstanceIcon";

const DEFAULT_PALETTES = { dark: GOAT_DARK_THEME_COLORS, light: GOAT_LIGHT_THEME_COLORS };
const GOAT_VIZ_BOOTSTRAP_HTML = goatVizBootstrapHtml(DEFAULT_PALETTES);

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const fn of cleanups.splice(0).reverse()) fn();
  document.documentElement.removeAttribute("data-redesign");
  document.body.innerHTML = "";
});

function mount(element: ReturnType<typeof createElement>) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => root.render(element));
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return container;
}

describe("ICON-PROVIDER-01 & ICON-SYSTEM-01: real ProviderGlyph SVG & zero 2-letter monograms", () => {
  it("renders real SVG marks for known providers and crisp monochrome Cpu SVG fallback for unknown drivers", () => {
    for (const [driver, name] of [
      ["codex", "Codex"],
      ["claudeAgent", "Claude"],
      ["opencode", "OpenCode"],
      ["gemini", "Gemini"],
      ["customUnknownDriver", "Custom Unknown"],
    ] as const) {
      const container = mount(
        createElement(ProviderInstanceIcon, {
          driverKind: ProviderDriverKind.make(driver),
          displayName: name,
          showBadge: true,
        }),
      );
      expect(container.querySelector("svg")).not.toBeNull();
      // Never emit 2-letter uppercase monogram text badges or an empty gray corner dot when no accentColor is set.
      expect(container.textContent?.trim()).toBe("");
      expect(container.querySelector("[data-provider-accent-dot]")).toBeNull();
    }

    // When a custom accentColor IS configured (multi-account distinction), render the colored accent dot.
    const accented = mount(
      createElement(ProviderInstanceIcon, {
        driverKind: ProviderDriverKind.make("codex"),
        displayName: "Codex Work",
        showBadge: true,
        accentColor: "#3b82f6",
      }),
    );
    expect(accented.querySelector("[data-provider-accent-dot]")).not.toBeNull();
  });

  it("renderProviderGlyph returns an inline SVG element for all drivers including unknown fallback", () => {
    for (const driver of ["codex", "claudeAgent", "opencode", "gemini", "unknownProvider"]) {
      const glyph = renderProviderGlyph({
        driverKind: ProviderDriverKind.make(driver),
        x: -7,
        y: -7,
        size: 14,
      });
      expect(glyph).not.toBeNull();
    }
  });

  it("ProjectIconBadge uses a monochrome folder SVG instead of 📁 when emoji is empty", () => {
    const container = mount(
      createElement(ProjectIconBadge, {
        title: "Demo Project",
        icon: { kind: "emoji", emoji: "" },
        size: 32,
      }),
    );
    expect(container.querySelector("svg")).not.toBeNull();
    expect(container.textContent).not.toContain("📁");
  });
});

describe("§5 Content rendering polish & stub removal", () => {
  it("always resolves WCAG AA readable light syntax theme without data-redesign gate and uses calm diff washes", () => {
    document.documentElement.removeAttribute("data-redesign");
    expect(resolveDiffThemeName("light")).toBe(READABLE_LIGHT_THEME_NAME);
    expect(DIFF_SURFACE_THEME_UNSAFE_CSS).not.toContain("calc(50%");
    expect(DIFF_SURFACE_THEME_UNSAFE_CSS).not.toContain("calc(35%");
    expect(DIFF_SURFACE_THEME_UNSAFE_CSS).toContain("--surface-code-well");
  });

  it("unifies code well palette tokens onto Light #f7f7f8 / Dark OLED #0a0a0b", () => {
    expect(GOAT_LIGHT_THEME_COLORS.codeBackground.toLowerCase()).toBe("#f7f7f8");
    expect(GOAT_DARK_THEME_COLORS.codeBackground.toLowerCase()).toBe("#0a0a0b");
  });

  it("inherits system sans font in Visualize .btn/.nav.nav-pills and syncs goat-fullscreen toggle", () => {
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toMatch(/\.btn\{[^}]*font-family:inherit/);
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toMatch(/\.nav\.nav-pills button[^}]*font-family:inherit/);
    expect(GOAT_VIZ_BOOTSTRAP_HTML).toContain('classList.toggle("goat-fullscreen"');
    const msg = goatVizThemeMessage(htmlRenderTheme(GOAT_LIGHT_THEME_COLORS, "light"), {
      fullscreen: true,
    });
    expect(msg.fullscreen).toBe(true);
  });

  it("removes stale Coming soon text from goatConnect constants", () => {
    expect(GOAT_CONNECT_COMING_SOON.status).not.toMatch(/coming soon/i);
    expect(GOAT_CONNECT_CLI_COMING_SOON_MESSAGE).not.toMatch(/coming soon/i);
  });
});
