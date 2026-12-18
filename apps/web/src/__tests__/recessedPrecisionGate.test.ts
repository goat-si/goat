// Phase 18 Permanent Recessed Precision Regression Contract Suite (DESIGN.md §1–§11, INV-01..INV-10).
// Runs in the standard web unit suite (`pnpm --filter @goat2/web test`, `ci:web`) so any regression
// in INV-02, INV-06, INV-07, INV-09, INV-10, or 6-palette Light/Dark WCAG AA contrast fails immediately.
import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import {
  BUILT_IN_THEMES as SHARED_BUILT_IN_THEMES,
  GOAT_DARK_THEME_COLORS as SHARED_DARK_COLORS,
  GOAT_LIGHT_THEME_COLORS as SHARED_LIGHT_COLORS,
  THEME_COLOR_ROLES,
  getThemeColorsForAppearance,
} from "@goat2/client/theme-palettes";
import { DEFAULT_SANS_FONT_STACK } from "../appearanceFonts.ts";
import {
  BUILT_IN_THEMES as WEB_BUILT_IN_THEMES,
  GOAT_DARK_THEME_COLORS as WEB_DARK_COLORS,
  GOAT_LIGHT_THEME_COLORS as WEB_LIGHT_COLORS,
} from "../lib/themePaletteColors.ts";
import {
  isRecessedPrecisionWebSource,
  measureRecessedPrecisionRatchet,
  stripCssComments,
  stripTsComments,
} from "../../../../scripts/lib/ratchet-recessed-precision.ts";

const REPO_ROOT = path.resolve(import.meta.dirname, "../../../..");
const WEB_SRC_ROOT = path.resolve(import.meta.dirname, "..");

const KOREAN_SANS_FAMILIES = [
  '"Pretendard Variable"',
  '"Pretendard"',
  '"Apple SD Gothic Neo"',
  '"Malgun Gothic"',
] as const;

const GUARDED_CHROME_DIRS = [
  "sidebar/",
  "composer/",
  "shell/",
  "components/chat/",
  "components/sidebar/",
  "bot-home/",
  "details/",
  "threads/",
  "fleet/",
  "inbox/",
  "forge/",
] as const;

function walkWebProdFiles(dir: string, out: string[] = []): string[] {
  for (const name of fs.readdirSync(dir)) {
    const full = path.join(dir, name);
    const stat = fs.statSync(full);
    if (stat.isDirectory()) {
      if (name === "test" || name === "__tests__") continue;
      walkWebProdFiles(full, out);
      continue;
    }
    const relFromRepo = path.relative(REPO_ROOT, full).replaceAll("\\", "/");
    if (isRecessedPrecisionWebSource(relFromRepo)) {
      out.push(relFromRepo);
    }
  }
  return out.sort();
}

function readRepo(relPath: string): string {
  return fs.readFileSync(path.join(REPO_ROOT, relPath), "utf8");
}

function parseHexRgb(hex: string): [number, number, number] {
  expect(hex).toMatch(/^#[0-9a-f]{6}$/i);
  return [
    Number.parseInt(hex.slice(1, 3), 16),
    Number.parseInt(hex.slice(3, 5), 16),
    Number.parseInt(hex.slice(5, 7), 16),
  ];
}

function relativeLuminance(hex: string): number {
  const [r, g, b] = parseHexRgb(hex).map((channel) => {
    const s = channel / 255;
    return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  }) as [number, number, number];
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrastRatio(a: string, b: string): number {
  const [hi, lo] = [relativeLuminance(a), relativeLuminance(b)].sort((x, y) => y - x) as [
    number,
    number,
  ];
  return (hi + 0.05) / (lo + 0.05);
}

describe("GOAT 2 Recessed Precision — Phase 18 Permanent Regression Gate", () => {
  const prodFiles = walkWebProdFiles(WEB_SRC_ROOT);

  it("enforces zero INV-02/INV-06/INV-07/INV-09/INV-10 static regressions across all production apps/web/src files", () => {
    expect(prodFiles.length).toBeGreaterThan(200);
    const findings = measureRecessedPrecisionRatchet(REPO_ROOT, prodFiles).map(
      (finding) => `${finding.file}:${finding.line} ${finding.detail}`,
    );
    expect(findings).toEqual([]);
  });

  it("INV-07: clamps reading typography tokens >= 12px and keeps Korean sans fallback stack in --font-sans", () => {
    const appCss = stripCssComments(readRepo("apps/web/src/app.css"));
    const indexCss = stripCssComments(readRepo("apps/web/src/index.css"));

    for (const family of KOREAN_SANS_FAMILIES) {
      expect(appCss, `app.css missing ${family}`).toContain(family);
      expect(indexCss, `index.css missing ${family}`).toContain(family);
      expect(DEFAULT_SANS_FONT_STACK, `DEFAULT_SANS_FONT_STACK missing ${family}`).toContain(family);
    }

    for (const clampedToken of [
      "--text-sm: max(12px, 0.875rem);",
      "--text-xs: max(12px, 0.75rem);",
      "--text-2xs: max(12px, 0.75rem);",
      "--text-3xs: max(12px, 0.75rem);",
      "--text-work-log: max(12px, 0.78125rem);",
      "--text-composer-control: max(12px, calc(var(--text-base) * var(--composer-control-text-scale, 1)));",
      "--text-composer-control-sm: max(12px, calc(var(--text-sm) * var(--composer-control-text-scale, 1)));",
    ]) {
      expect(indexCss, `index.css must clamp ${clampedToken}`).toContain(clampedToken);
    }
  });

  it("INV-09: forbids Sparkles/Ghost/Command-for-terminal regressions in solar icons and guarded core chrome", () => {
    const solarIndex = stripTsComments(readRepo("apps/web/src/components/solar/index.tsx"));
    const solarNodes = stripTsComments(readRepo("apps/web/src/components/solar/nodes.ts"));

    expect(solarIndex).toContain("TERMINAL_PROMPT_NODE");
    expect(solarIndex).toContain("BOT_GEOMETRIC_NODE");
    expect(solarIndex).toContain("BRAIN_GEOMETRIC_NODE");
    expect(solarIndex).toContain("SPARKLES_GEOMETRIC_NODE");
    expect(solarNodes).toContain('"stroke-width": "1.5"');

    // Memory's local SparklesIcon stays a geometric diamond + dot (zero 4-point sparkle star path).
    const memoryIcons = stripTsComments(readRepo("apps/web/src/settings/memory/memoryIcons.tsx"));
    expect(memoryIcons).toContain('polygon points="12 4 20 12 12 20 4 12"');

    // Guarded core chrome must never import or render SparklesIcon.
    const sparklesChromeHits: string[] = [];
    for (const relPath of prodFiles) {
      const sub = relPath.slice("apps/web/src/".length);
      if (!GUARDED_CHROME_DIRS.some((dir) => sub.startsWith(dir))) continue;
      if (!/\.(?:tsx?)$/.test(relPath)) continue;
      const raw = readRepo(relPath);
      // Comment stripping only blanks characters to spaces, so a file without the raw token cannot match after stripping.
      if (!raw.includes("SparklesIcon")) continue;
      const stripped = stripTsComments(raw);
      if (/\bSparklesIcon\b/.test(stripped)) {
        sparklesChromeHits.push(relPath);
      }
    }
    expect(sparklesChromeHits).toEqual([]);
  });

  it("INV-10: locks button/dialog will-change, core CSS shadow transitions, rowVisibility content-visibility, and offscreen orb pause gate", () => {
    const buttonTsx = stripTsComments(readRepo("apps/web/src/components/ui/button.tsx"));
    const dialogStyles = stripTsComments(readRepo("apps/web/src/components/ui/dialog-styles.ts"));
    expect(buttonTsx).not.toContain("will-change");
    expect(dialogStyles).not.toContain("will-change");

    for (const cssPath of [
      "apps/web/src/app.css",
      "apps/web/src/index.css",
      "apps/web/src/lift-entry.css",
    ]) {
      const stripped = stripCssComments(readRepo(cssPath));
      expect(stripped, cssPath).not.toMatch(/\btransition(?:-property)?\s*:[^;{}]*\bbox-shadow\b/);
    }

    const rowVis = stripCssComments(readRepo("apps/web/src/timeline/rowVisibility.css"));
    expect(rowVis).toContain("content-visibility: auto;");

    const orbCanvas = stripTsComments(readRepo("apps/web/src/voice/LiveVoiceOrbCanvas.tsx"));
    expect(orbCanvas).toContain("IntersectionObserver");
    expect(orbCanvas).toContain('host.toggleAttribute("data-orb-paused", !visible)');

    const orbCss = stripCssComments(readRepo("apps/web/src/voice/liveVoiceOrb.css"));
    expect(orbCss).toContain("data-orb-paused");
    expect(orbCss).toContain("animation-play-state: paused");
  });

  it("6 Palettes x Light/Dark: keeps shared @goat2/client and web palettes 1:1 synced and WCAG 2.2 AA (>= 4.5:1)", () => {
    const webPalettes = [
      { id: "stock", light: WEB_LIGHT_COLORS, dark: WEB_DARK_COLORS },
      ...WEB_BUILT_IN_THEMES.map((theme) => ({
        id: theme.id,
        light: getThemeColorsForAppearance(theme, "light")!,
        dark: getThemeColorsForAppearance(theme, "dark")!,
      })),
    ];
    const sharedPalettes = [
      { id: "stock", light: SHARED_LIGHT_COLORS, dark: SHARED_DARK_COLORS },
      ...SHARED_BUILT_IN_THEMES.map((theme) => ({
        id: theme.id,
        light: getThemeColorsForAppearance(theme, "light")!,
        dark: getThemeColorsForAppearance(theme, "dark")!,
      })),
    ];

    expect(webPalettes.map((p) => p.id)).toEqual([
      "stock",
      "goat-chat",
      "grove",
      "ocean",
      "ember",
      "iris",
    ]);
    expect(sharedPalettes).toEqual(webPalettes);

    let checkedPairs = 0;
    for (const palette of webPalettes) {
      for (const appearance of ["light", "dark"] as const) {
        const c = palette[appearance];
        for (const role of THEME_COLOR_ROLES) {
          expect(c[role], `${palette.id}.${appearance}.${role}`).toMatch(/^#[0-9a-f]{6}$/i);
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
            checkedPairs += 1;
            expect(
              contrastRatio(ink, surf),
              `${palette.id}.${appearance}: ${inkName} (${ink}) on ${surfName} (${surf})`,
            ).toBeGreaterThanOrEqual(4.5);
          }
        }

        const directPairs: ReadonlyArray<readonly [string, string, string]> = [
          ["accentForeground on accent", c.accentForeground, c.accent],
          ["messageActionForeground on messageAction", c.messageActionForeground, c.messageAction],
          ["searchMatchForeground on searchMatchBackground", c.searchMatchForeground, c.searchMatchBackground],
          [
            "searchMatchActiveForeground on searchMatchActiveBackground",
            c.searchMatchActiveForeground,
            c.searchMatchActiveBackground,
          ],
        ];
        for (const [label, fg, bg] of directPairs) {
          checkedPairs += 1;
          expect(contrastRatio(fg, bg), `${palette.id}.${appearance}: ${label}`).toBeGreaterThanOrEqual(4.5);
        }
      }
    }
    // 6 palettes x 2 appearances x (6 inks * 10 surfaces + 4 direct pairs) = 768 AA pairs.
    expect(checkedPairs).toBe(768);
  });
});
