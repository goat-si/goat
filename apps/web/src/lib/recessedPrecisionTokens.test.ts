// Phase 02 Recessed Precision token, 6-palette WCAG AA contrast, CSS architecture, and web/mobile boundary guard.
import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import {
  GOAT_DARK_THEME_COLORS as SHARED_DARK_COLORS,
  GOAT_LIGHT_THEME_COLORS as SHARED_LIGHT_COLORS,
  THEME_COLOR_ROLES,
  getThemeColorsForAppearance,
} from "@goat2/client/theme-palettes";
import {
  BUILT_IN_THEMES,
  GOAT_DARK_THEME_COLORS,
  GOAT_LIGHT_THEME_COLORS,
} from "./themePaletteColors.ts";
import { paletteDeclarations } from "../appearancePaletteTokens.ts";
import { APPLIED_CSS_PROPERTIES } from "../appearanceThemeImport.ts";
import { DEFAULT_SANS_FONT_STACK } from "../appearanceFonts.ts";

const SRC_ROOT = path.resolve(import.meta.dirname, "..");

function readWeb(relPath: string): string {
  return fs.readFileSync(path.join(SRC_ROOT, relPath), "utf8");
}

function rgb(hex: string): [number, number, number] {
  expect(hex).toMatch(/^#[0-9a-f]{6}$/i);
  return [1, 3, 5].map((i) => Number.parseInt(hex.slice(i, i + 2), 16)) as [number, number, number];
}

function luminance(hex: string): number {
  const linear = rgb(hex).map((byte) => {
    const c = byte / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * linear[0]! + 0.7152 * linear[1]! + 0.0722 * linear[2]!;
}

function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
}

describe("Phase 02 Recessed Precision 6-palette & CSS token contracts", () => {
  it("populates all 61 ThemeColorRole keys and passes WCAG 2.2 AA (>= 4.5:1) across all 6 palettes x Light/Dark", () => {
    const allPalettes = [
      { id: "stock", light: GOAT_LIGHT_THEME_COLORS, dark: GOAT_DARK_THEME_COLORS },
      ...BUILT_IN_THEMES.map((theme) => ({
        id: theme.id,
        light: getThemeColorsForAppearance(theme, "light")!,
        dark: getThemeColorsForAppearance(theme, "dark")!,
      })),
    ];
    expect(allPalettes).toHaveLength(6);

    for (const palette of allPalettes) {
      for (const appearance of ["light", "dark"] as const) {
        const c = palette[appearance];
        for (const role of THEME_COLOR_ROLES) {
          expect(c[role], `${palette.id}.${appearance}.${role}`).toMatch(/^#[0-9a-f]{6}$/i);
        }

        // Shared neutral chrome, sidebar, overlay, code-well, row states, ink, and signals (FE-COLOR-RESTRAINT-01).
        if (appearance === "light") {
          expect(c.chrome).toBe("#f1f2f4");
          expect(c.sidebar).toBe("#f6f6f8");
          expect(c.surfaceOverlay).toBe("#ffffff");
          expect(c.codeBackground).toBe("#f5f6f8");
          expect(c.sidebarRowHover).toBe("#eaecf0");
          expect(c.sidebarRowActive).toBe("#ffffff");
          expect(c.sidebarRowSelected).toBe("#e0e4eb");
          expect(c.text).toBe("#15171b");
          expect(c.textMuted).toBe("#363e49");
          expect(c.placeholder).toBe("#555e6b");
          expect(c.messageAction).toBe("#15171b");
          expect(c.errorForeground).toBe("#b51d2b");
          expect(c.warningForeground).toBe("#9a4708");
        } else {
          expect(c.chrome).toBe("#0b0b0d");
          expect(c.sidebar).toBe("#101013");
          expect(c.surfaceOverlay).toBe("#363940");
          expect(c.codeBackground).toBe("#101114");
          expect(c.sidebarRowHover).toBe("#1c1e23");
          expect(c.sidebarRowActive).toBe("#2c3038");
          expect(c.sidebarRowSelected).toBe("#23262d");
          expect(c.text).toBe("#f1f2f5");
          expect(c.textMuted).toBe("#bcc2cf");
          expect(c.placeholder).toBe("#9ba3b3");
          expect(c.messageAction).toBe("#f1f2f5");
          expect(c.errorForeground).toBe("#ff7b86");
          expect(c.warningForeground).toBe("#fcd34d");
        }

        const surfaces = [
          ["chrome", c.chrome],
          ["sidebar", c.sidebar],
          ["canvas", c.canvas],
          ["codeBackground", c.codeBackground],
          ["surface", c.surface],
          ["surfaceRaised", c.surfaceRaised],
          ["surfaceOverlay", c.surfaceOverlay],
          ["sidebarRowHover", c.sidebarRowHover],
          ["sidebarRowActive", c.sidebarRowActive],
          ["sidebarRowSelected", c.sidebarRowSelected],
        ] as const;
        const inks = [
          ["text", c.text],
          ["mutedForeground", c.mutedForeground],
          ["placeholder", c.placeholder],
          ["accent", c.accent],
          ["errorForeground", c.errorForeground],
          ["warningForeground", c.warningForeground],
        ] as const;

        for (const [inkName, ink] of inks) {
          for (const [surfName, surf] of surfaces) {
            expect(
              contrast(ink, surf),
              `${palette.id}.${appearance}: ${inkName} (${ink}) on ${surfName} (${surf})`,
            ).toBeGreaterThanOrEqual(4.5);
          }
        }
        expect(
          contrast(c.accentForeground, c.accent),
          `${palette.id}.${appearance}: accentForeground on accent`,
        ).toBeGreaterThanOrEqual(4.5);
        expect(
          contrast(c.messageActionForeground, c.messageAction),
          `${palette.id}.${appearance}: messageActionForeground on messageAction`,
        ).toBeGreaterThanOrEqual(4.5);
      }
    }
  });

  it("keeps shared @goat2/client/theme-palettes synced to Recessed Precision Stock HEX values (Wave 3A)", () => {
    expect(SHARED_LIGHT_COLORS.canvas).toBe("#fbfcfd");
    expect(SHARED_DARK_COLORS.canvas).toBe("#16171a");
  });

  it("maps bevel-outer -> surface, bevel-inner/composer -> surfaceRaised, and clears every emitted property", () => {
    const appliedSet = new Set(APPLIED_CSS_PROPERTIES);
    for (const appearance of ["light", "dark"] as const) {
      const colors = appearance === "dark" ? GOAT_DARK_THEME_COLORS : GOAT_LIGHT_THEME_COLORS;
      const decls = new Map(paletteDeclarations(colors, appearance));
      expect(decls.get("--surface-shell")).toBe(colors.chrome);
      expect(decls.get("--goat2-bg")).toBe(colors.chrome);
      expect(decls.get("--surface-bevel-outer")).toBe(colors.surface);
      expect(decls.get("--surface-bevel-inner")).toBe(colors.surfaceRaised);
      expect(decls.get("--goat2-composer")).toBe(colors.surfaceRaised);
      expect(decls.get("--goat-composer-fill")).toBe(colors.surfaceRaised);
      expect(decls.get("--primary")).toBe(colors.messageAction);
      expect(decls.get("--fg-faint")).toBe(colors.placeholder);
      expect(decls.get("--surface-row-hover")).toBe(colors.sidebarRowHover);
      expect(decls.get("--surface-row-active")).toBe(colors.sidebarRowActive);
      expect(decls.get("--surface-row-selected")).toBe(colors.sidebarRowSelected);
      expect(decls.get("--surface-page")).toBe(colors.chrome);
      expect(decls.get("--surface-card")).toBe(appearance === "dark" ? colors.surface : colors.surfaceRaised);
      expect(decls.get("--segment-track")).toBe(appearance === "dark" ? colors.sidebarRowHover : colors.sidebarRowSelected);
      expect(decls.get("--segment-thumb")).toBe(appearance === "dark" ? colors.surfaceOverlay : colors.surfaceRaised);
      expect(decls.get("--signal-needs")).toBe(colors.warningForeground);
      expect(decls.get("--signal-unread")).toBe(colors.accent);
      expect(decls.get("--fg-link")).toBe(colors.accent);
      for (const prop of decls.keys()) {
        expect(appliedSet.has(prop), `${prop} must be listed in APPLIED_CSS_PROPERTIES`).toBe(true);
      }
    }

    // Custom theme regression guard: when messageAction differs from text (e.g. yellow button with black ink on black text),
    // shell primary buttons (--fg-primary/--goat2-ink background + --fg-on-primary/--goat2-primary-ink text) keep >= 4.5:1 contrast.
    const customDecls = new Map(
      paletteDeclarations(
        {
          canvas: "#ffffff",
          text: "#111111",
          accent: "#113388",
          accentForeground: "#ffffff",
          messageAction: "#facc15",
          messageActionForeground: "#111111",
        },
        "light",
      ),
    );
    expect(contrast(customDecls.get("--fg-on-primary")!, customDecls.get("--fg-primary")!)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(customDecls.get("--goat2-primary-ink")!, customDecls.get("--goat2-ink")!)).toBeGreaterThanOrEqual(4.5);

    // Custom theme where messageAction is white while default messageActionForeground stayed white: --primary-foreground must stay >= 4.5:1.
    const whiteActionDecls = new Map(
      paletteDeclarations(
        {
          canvas: "#ffffff",
          text: "#000000",
          accent: "#115ea6",
          accentForeground: "#ffffff",
          messageAction: "#ffffff",
          messageActionForeground: "#ffffff",
        },
        "light",
      ),
    );
    expect(contrast(whiteActionDecls.get("--primary-foreground")!, whiteActionDecls.get("--primary")!)).toBeGreaterThanOrEqual(4.5);

    // Custom theme with translucent alpha canvas (#ffffff6b) + black text: shell primary buttons must pick opaque readable ink.
    const alphaCanvasDecls = new Map(
      paletteDeclarations(
        {
          canvas: "#ffffff6b",
          text: "#000000",
          accent: "#115ea6",
          accentForeground: "#ffffff",
        },
        "light",
      ),
    );
    expect(alphaCanvasDecls.get("--fg-on-primary")).toBe("#ffffff");
    expect(alphaCanvasDecls.get("--goat2-primary-ink")).toBe("#ffffff");
  });

  it("keeps needs-you, unread and link colours readable on every surface of the built-in palettes and of imported themes", () => {
    const surfaces = ["--surface-well", "--surface-page", "--surface-sidebar", "--surface-card", "--surface-popover", "--surface-row-selected"];
    const signals = ["--signal-needs", "--signal-unread", "--fg-link"];
    const hex = (value: string) =>
      value.startsWith("rgb(")
        ? "#" + value.slice(4, -1).split(" ").map((c) => Number(c).toString(16).padStart(2, "0")).join("")
        : value;
    const themes = [
      { id: "stock", light: GOAT_LIGHT_THEME_COLORS, dark: GOAT_DARK_THEME_COLORS },
      ...BUILT_IN_THEMES.map((theme) => ({
        id: theme.id,
        light: getThemeColorsForAppearance(theme, "light")!,
        dark: getThemeColorsForAppearance(theme, "dark")!,
      })),
      // An import that names only a pale accent and a pale warning on white, and dim ones on a mid grey.
      {
        id: "weak import",
        light: { ...GOAT_LIGHT_THEME_COLORS, accent: "#9fd0ff", warningForeground: "#ffe08a" },
        dark: { ...GOAT_DARK_THEME_COLORS, canvas: "#30343c", accent: "#2a4a80", warningForeground: "#6b4a00" },
      },
    ];
    for (const theme of themes) {
      for (const appearance of ["light", "dark"] as const) {
        const decls = new Map(paletteDeclarations(theme[appearance], appearance));
        for (const signal of signals) {
          for (const surface of surfaces) {
            expect(
              contrast(hex(decls.get(signal)!), decls.get(surface)!),
              theme.id + "." + appearance + ": " + signal + " on " + surface,
            ).toBeGreaterThanOrEqual(4.5);
          }
        }
        // Labels on both parts of a segmented control, and a card that is lighter than its page.
        for (const surface of ["--segment-track", "--segment-thumb", "--surface-card", "--surface-page"]) {
          for (const ink of ["--fg-primary", "--fg-muted"]) {
            expect(contrast(decls.get(ink)!, decls.get(surface)!), ink + " on " + surface).toBeGreaterThanOrEqual(4.5);
          }
        }
        expect(luminance(decls.get("--surface-card")!)).toBeGreaterThan(luminance(decls.get("--surface-page")!));
        expect(luminance(decls.get("--segment-thumb")!)).toBeGreaterThan(luminance(decls.get("--segment-track")!));
      }
    }
  });

  it("makes the chosen row the most visible one on a card, the composer and an overlay in every palette and in imported themes", () => {
    const appCss = readWeb("app.css");
    const amount = (token: string) => Number(new RegExp(token + ": color-mix\\(in srgb, var\\(--fg-primary\\) (\\d+)%, transparent\\);").exec(appCss)![1]) / 100;
    const [rest, hover, tint] = ["--raised-row-rest", "--raised-row-hover", "--raised-row-selected"].map(amount) as [number, number, number];
    // Without a palette: light has the grey of every other chosen row, dark a tint of the ink.
    expect(appCss.slice(appCss.indexOf(":root {"), appCss.indexOf("html.wco {"))).toContain("--raised-row-selected: var(--surface-row-selected);");
    expect(appCss.slice(appCss.indexOf("html.dark {"), appCss.indexOf("@media (resolution >= 1.5x)"))).toMatch(/--raised-row-selected: color-mix/);
    const over = (ink: string, surface: string, share: number) =>
      "#" + rgb(ink).map((c, i) => Math.round(c * share + rgb(surface)[i]! * (1 - share)).toString(16).padStart(2, "0")).join("");
    const themes = [
      { id: "stock", light: GOAT_LIGHT_THEME_COLORS, dark: GOAT_DARK_THEME_COLORS },
      ...BUILT_IN_THEMES.map((theme) => ({
        id: theme.id,
        light: getThemeColorsForAppearance(theme, "light")!,
        dark: getThemeColorsForAppearance(theme, "dark")!,
      })),
      // Imports whose row colour is the colour of their cards.
      {
        id: "flat import",
        light: { ...GOAT_LIGHT_THEME_COLORS, sidebarRowSelected: GOAT_LIGHT_THEME_COLORS.surfaceRaised },
        dark: { ...GOAT_DARK_THEME_COLORS, sidebarRowSelected: GOAT_DARK_THEME_COLORS.surface, canvas: "#30343c" },
      },
    ];
    for (const theme of themes) {
      for (const appearance of ["light", "dark"] as const) {
        const decls = new Map(paletteDeclarations(theme[appearance], appearance));
        const ink = decls.get("--fg-primary")!;
        const row = decls.get("--raised-row-selected")!;
        // One grey for every chosen row in light. A theme whose grey is its card's own colour gets the tint instead.
        if (appearance === "light" && theme.id !== "flat import") expect(row).toBe(decls.get("--surface-row-selected"));
        else expect(row).toBe("rgb(" + rgb(ink).join(" ") + " / " + tint + ")");
        for (const token of ["--surface-card", "--surface-bevel-inner", "--surface-popover"]) {
          const surface = decls.get(token)!;
          const seen = (share: number) => contrast(over(ink, surface, share), surface);
          const chosen = row.startsWith("#") ? row : over(ink, surface, tint);
          const at = theme.id + "." + appearance + " on " + token;
          expect(contrast(chosen, surface), at).toBeGreaterThanOrEqual(1.2);
          expect(contrast(chosen, surface), at).toBeGreaterThan(seen(hover) + 0.05);
          expect(seen(hover), at).toBeGreaterThan(seen(rest) + 0.02);
          for (const label of [ink, decls.get("--fg-muted")!]) {
            expect(contrast(label, chosen), at).toBeGreaterThanOrEqual(4.5);
          }
        }
      }
    }
    // Rows that sit on a raised surface never take the fill made for a floor.
    for (const file of ["inbox/InboxDecisionCard.tsx", "inbox/InboxRequestCards.tsx", "components/chat/ComposerPendingUserInputPanel.tsx",
      "settings/memory/MemoryFileTree.tsx", "settings/bot/BotPicker.tsx", "settings/bot/ToolsCard.tsx"]) {
      expect(readWeb(file), file).not.toMatch(/--surface-row-selected|--goat2-row-selected|--goat2-selected-strong/);
    }
  });

  it("keeps the label of a filled danger button readable at rest and under the pointer in every palette and in imported themes", () => {
    const hex = (value: string) =>
      value.startsWith("#") ? value : "#" + value.slice(4, -1).split(" ").map((c) => Number(c).toString(16).padStart(2, "0")).join("");
    const appCss = readWeb("app.css");
    const root = appCss.slice(appCss.indexOf(":root {"), appCss.indexOf("html.wco {"));
    const dark = appCss.slice(appCss.indexOf("html.dark {"), appCss.indexOf("@media (resolution >= 1.5x)"));
    // The default look, without a palette.
    for (const block of [root, dark]) {
      const value = (token: string) => new RegExp(token + ": (#[0-9A-F]{6});").exec(block)![1]!;
      const fill = value("--signal-danger");
      const toward = /--danger-fill-hover: color-mix\(in srgb, var\(--danger-fill\) 90%, (#[0-9A-F]{6})\);/.exec(block)![1]!;
      const hover = "#" + rgb(fill).map((c, i) => Math.round(c * 0.9 + rgb(toward)[i]! * 0.1).toString(16).padStart(2, "0")).join("");
      for (const state of [fill, hover]) expect(contrast(value("--fg-on-danger"), state)).toBeGreaterThanOrEqual(4.5);
    }
    expect(root).toContain("--danger-fill: var(--signal-danger);");
    const reds = ["#ff7b86", "#b51d2b", "#e5484d", "#d64545", "#c65f5f", "#fecaca", "#7f1d1d", "#777777", "rgb(255 0 0 / 0.5)", "oklch(0.64 0.2 25)"];
    const themes = [
      { id: "stock", light: GOAT_LIGHT_THEME_COLORS, dark: GOAT_DARK_THEME_COLORS },
      ...BUILT_IN_THEMES.map((theme) => ({
        id: theme.id,
        light: getThemeColorsForAppearance(theme, "light")!,
        dark: getThemeColorsForAppearance(theme, "dark")!,
      })),
      ...reds.map((red) => ({
        id: "import " + red,
        light: { ...GOAT_LIGHT_THEME_COLORS, errorForeground: red },
        dark: { ...GOAT_DARK_THEME_COLORS, errorForeground: red },
      })),
    ];
    for (const theme of themes) {
      for (const appearance of ["light", "dark"] as const) {
        const decls = new Map(paletteDeclarations(theme[appearance], appearance));
        for (const fill of ["--danger-fill", "--danger-fill-hover"]) {
          expect(contrast(hex(decls.get("--fg-on-danger")!), hex(decls.get(fill)!)), theme.id + "." + appearance + " " + fill).toBeGreaterThanOrEqual(4.5);
        }
      }
    }
    // Every filled danger button takes its label from the same token.
    for (const file of ["components/ui/button.tsx", "components/ui/badge.tsx", "settings/AccountDeletionDialog.tsx", "settings/AccountDeletionPendingCard.tsx",
      "settings/memory/MemoryForgetDialog.tsx", "preview-sessions/PreviewSessionStack.tsx"]) {
      expect(readWeb(file), file).toContain("--fg-on-danger");
      expect(readWeb(file), file).not.toMatch(/bg-destructive text-white|--goat2-danger-strong/);
    }
  });

  it("keeps labels readable on the quiet fill of a secondary button on a page, a card, a sidebar and an open menu", () => {
    const appCss = readWeb("app.css");
    const percent = (token: string, block: string) =>
      Number(new RegExp(token + ": color-mix\\(in srgb, var\\(--(?:fg-primary|signal-danger)\\) (\\d+)%").exec(block)![1]) / 100;
    const root = appCss.slice(appCss.indexOf(":root {"), appCss.indexOf("html.wco {"));
    const dark = appCss.slice(appCss.indexOf("html.dark {"), appCss.indexOf("@media (resolution >= 1.5x)"));
    const over = (fg: string, bg: string, amount: number) =>
      "#" + rgb(fg).map((c, i) => Math.round(c * amount + rgb(bg)[i]! * (1 - amount)).toString(16).padStart(2, "0")).join("");
    for (const [colors, appearance, block] of [
      [GOAT_LIGHT_THEME_COLORS, "light", root],
      [GOAT_DARK_THEME_COLORS, "dark", dark],
    ] as const) {
      const decls = new Map(paletteDeclarations(colors, appearance));
      const ink = decls.get("--fg-primary")!;
      for (const token of ["--control-fill", "--control-fill-hover"]) {
        for (const surface of ["--surface-well", "--surface-page", "--surface-card", "--surface-sidebar", "--surface-popover"]) {
          const fill = over(ink, decls.get(surface)!, percent(token, root));
          for (const label of [ink, decls.get("--fg-muted")!]) {
            expect(contrast(label, fill), appearance + " " + token + " on " + surface).toBeGreaterThanOrEqual(4.5);
          }
        }
      }
      const danger = decls.get("--signal-danger")!;
      // Light tints whatever is below; dark mixes with the shell and is opaque.
      const floors = appearance === "dark" ? ["--surface-shell"] : ["--surface-well", "--surface-page", "--surface-card", "--surface-popover"];
      for (const token of ["--control-fill-danger", "--control-fill-danger-hover"]) {
        for (const floor of floors) {
          const fill = over(danger, decls.get(floor)!, percent(token, block));
          expect(contrast(danger, fill), appearance + " " + token + " on " + floor).toBeGreaterThanOrEqual(4.5);
        }
      }
    }
  });

  it("writes quiet text in an ink of the palette and never in a thinned one", () => {
    // Below about 80 percent the muted ink falls under 4.5:1 on a code well or a page. --secondary-label is the quietest ink
    // that reads on every surface (DESIGN.md 2.2). A thinned ink stays for icons.
    const thin = /(?<![:\w-])text-(?:muted-foreground|secondary-label)\/(?:[1-6][0-9]|7[0-5])(?![0-9])/;
    const text = /\btext-(?:base|sm|xs|2xs|3xs|work-log|\[)|\btruncate\b|\bfont-mono\b/;
    const thinned: string[] = [];
    for (const file of fs.readdirSync(SRC_ROOT, { recursive: true, encoding: "utf8" })) {
      if (!file.endsWith(".tsx") || file.includes(".test.") || file.endsWith("LargePasteStrip.tsx")) continue; // Paste: a disabled button.
      readWeb(file).split("\n").forEach((line, i) => {
        if (thin.test(line) && text.test(line) && !/\bsize-[0-9]/.test(line)) thinned.push(file + ":" + (i + 1));
      });
    }
    expect(thinned).toEqual([]);
  });

  it("unifies sidebar tokens, defines 0.5px retina hairlines & Korean sans stack without bold-only Pretendard hijack or paper grain", () => {
    const appCss = readWeb("app.css");
    const indexCss = readWeb("index.css");
    const liftEntryCss = readWeb("lift-entry.css");
    const indexHtml = readWeb("../index.html");

    // Canonical sidebar unification.
    expect(appCss).toContain("--surface-sidebar: #F6F6F8;");
    expect(appCss).toContain("--surface-sidebar: #101013;");
    expect(appCss).toContain("--goat2-sidebar: var(--surface-sidebar);");
    expect(liftEntryCss).toContain("[data-v1] [data-app-sidebar]");
    expect(liftEntryCss).toContain("--sidebar: var(--surface-sidebar);");

    // Well geometry & 0.5px retina hairline tokens ready for Phase 03+.
    expect(appCss).toContain("--well-radius: 14px;");
    expect(appCss).toContain("--well-rim-top: rgb(21 23 27 / 0.07);");
    expect(appCss).toContain("--well-rim-top: rgb(255 255 255 / 0.09);");
    expect(appCss).toContain("@media (resolution >= 1.5x)");
    expect(appCss).toContain("--hairline-width: 0.5px;");
    expect(appCss).toContain("--border-subtle: rgb(21 23 27 / 0.11);");
    expect(appCss).toContain("--border-subtle: rgb(255 255 255 / 0.11);");

    // Korean font fallbacks + brand-only Pretendard @font-face protection.
    for (const family of ['"Pretendard Variable"', '"Pretendard"', '"Apple SD Gothic Neo"', '"Malgun Gothic"']) {
      expect(appCss).toContain(family);
      expect(indexCss).toContain(family);
      expect(DEFAULT_SANS_FONT_STACK).toContain(family);
    }
    expect(indexCss).toContain('font-family: "GOAT Brand Pretendard";');
    expect(indexCss).not.toMatch(/@font-face\s*\{[^}]*font-family:\s*"Pretendard";/);

    // Paper-grain <feTurbulence> noise removed.
    expect(indexCss).not.toContain("feTurbulence");
    expect(indexCss).toContain("--surface-grain: none;");
    expect(liftEntryCss).toContain("--surface-grain: none;");

    // Boot HTML pre-paint colors match Recessed Precision Stock.
    expect(indexHtml).toContain("background-color:#F1F2F4");
    expect(indexHtml).toContain("color-mix(in srgb,#0B0B0D,#1F1F21 var(--dark-lift,0%))");
    expect(indexHtml).toContain("var(--goat2-ink,#15171B)");
    expect(indexHtml).toContain("var(--goat2-ink,#F1F2F5)");
  });
});
