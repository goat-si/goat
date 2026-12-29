import { describe, expect, it } from "vitest";
import {
  getThemeColorsForMode,
  parseThemeFile,
  themeColorToHex,
  THEME_FILE_VERSION,
  toCanonicalThemeColor,
} from "./themePalette";
import {
  isVsCodeThemeFile,
  pairVsCodeThemes,
  parseThemeImport,
  parseVsCodeThemeFile,
  resolveThemeLabelCollisions,
} from "./vscodeThemeImport";

function asHex(value: string): string {
  const hex = themeColorToHex(value);
  if (!hex) throw new Error(`Expected a theme color, received ${value}`);
  return hex;
}

function contrastRatio(first: string, second: string): number {
  const luminance = (value: string) => {
    const hex = asHex(value).slice(1);
    return [0, 1, 2]
      .map((i) => Number.parseInt(hex.slice(i * 2, i * 2 + 2), 16) / 255)
      .map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4))
      .reduce((sum, c, i) => sum + c * [0.2126, 0.7152, 0.0722][i]!, 0);
  };
  const [l1, l2] = [luminance(first), luminance(second)];
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

function oklchParts(value: string): { chroma: number; hue: number } {
  const [, chroma, hue] = /^oklch\(\S+ (\S+) (\S+)\)$/.exec(value)!;
  return { chroma: Number(chroma), hue: Number(hue) };
}

const vsTheme = (colors: Record<string, unknown>, opts: { name?: string; type?: string } = {}) =>
  parseVsCodeThemeFile({ ...opts, colors });
const darkTheme = (name: string, bg: string, extra: Record<string, unknown> = {}) =>
  vsTheme({ "editor.background": bg, ...extra }, { name, type: "dark" });
const lightTheme = (name: string, bg: string, extra: Record<string, unknown> = {}) =>
  vsTheme({ "editor.background": bg, ...extra }, { name, type: "light" });

const VSCODE_DARK = {
  name: "pierre-dark-soft",
  type: "dark",
  colors: {
    "editor.background": "#171717",
    "editor.foreground": "#d4d4d4",
    foreground: "#d4d4d4",
    "sideBar.background": "#101010",
    "sideBar.foreground": "#8a8a8a",
    "sideBar.border": "#1d1d1d",
    focusBorder: "#69b1ff",
    "button.background": "#69b1ff",
    "button.foreground": "#171717",
    "input.border": "#2c2c2c",
    "input.placeholderForeground": "#525252",
    "terminal.background": "#101010",
    "terminal.foreground": "#8a8a8a",
    "list.hoverBackground": "#1f3e5e59",
    "list.activeSelectionBackground": "#1f3e5e99",
  },
  tokenColors: [],
};

describe("theme import text", () => {
  it("preserves conversion of ordinary VS Code JSON", () => {
    expect(parseThemeImport(JSON.stringify(VSCODE_DARK))).toEqual(parseVsCodeThemeFile(VSCODE_DARK));
  });

  it.each([
    '{ // line comment\n "name": "Test", "colors": { "editor.background": "#002b36" } }',
    '{ /* block comment */ "name": "Test", "colors": { "editor.background": "#002b36" } }',
    '{ "name": "Test", "colors": { "editor.background": "#002b36", }, "tokenColors": [ { "scope": ["comment",], "settings": {}, }, ], }',
  ])("imports VS Code JSONC without changing conversion: %s", (source) => {
    const theme = parseThemeImport(source);
    expect(theme).toMatchObject({ label: "Test", appearance: "dark" });
    expect(asHex(theme.colors.canvas)).toBe("#002b36");
  });

  it.each([
    "",
    '{ "name": "Test", "colors": { "editor.background": "#002b36" }',
    '{ "name": "Test" "colors": { "editor.background": "#002b36" } }',
    '{ "name": "Test", "colors": { "editor.background": "#002b36" } } /* unterminated',
    '{ "name": "Test", "colors": { "editor.background": "#002b36" } } extra',
  ])("rejects malformed input rather than using parser recovery: %s", (source) => {
    expect(() => parseThemeImport(source)).toThrow("That theme file is not valid JSON.");
  });

  it("preserves native theme parsing and strict JSON syntax", () => {
    const nativeTheme = { version: THEME_FILE_VERSION, name: "Native theme", appearance: "dark", colors: { canvas: "#002b36" } };
    const source = JSON.stringify(nativeTheme);
    expect(parseThemeImport(source)).toEqual(parseThemeFile(nativeTheme));
    expect(() => parseThemeImport(source.replace("{", "{ /* native theme */"))).toThrow();
    expect(() => parseThemeImport(source.slice(0, -1) + ",}")).toThrow();
  });

  it("still validates theme structure after parsing JSONC", () => {
    expect(() => parseThemeImport('{ /* not a theme */ "colors": { "editor.foreground": "#fff" } }')).toThrow(
      'no "editor.background"',
    );
    expect(() =>
      parseThemeImport('{ "version": 1, "name": "Bad native", "appearance": "dark", "colors": { "unknown": "#fff" } }'),
    ).toThrow('"unknown" is not a supported theme color role.');
  });
});

describe("VS Code theme import", () => {
  it("recognises workbench themes and rejects our own files", () => {
    expect(isVsCodeThemeFile(VSCODE_DARK)).toBe(true);
    expect(isVsCodeThemeFile({ type: "dark", tokenColors: [] })).toBe(true);
    expect(isVsCodeThemeFile({ version: THEME_FILE_VERSION, name: "Aurora", appearance: "light", colors: { canvas: "#ffffff" } })).toBe(false);
    expect(isVsCodeThemeFile("nope")).toBe(false);
  });

  it("carries the editor surfaces and accent across", () => {
    const theme = parseVsCodeThemeFile(VSCODE_DARK);
    expect(theme).toMatchObject({ label: "Pierre Dark Soft", appearance: "dark" });
    expect([
      asHex(theme.colors.canvas),
      asHex(theme.colors.text),
      asHex(theme.colors.accent),
      asHex(theme.colors.sidebar),
      asHex(theme.colors.terminalBackground),
    ]).toEqual(["#171717", "#d4d4d4", "#69b1ff", "#101010", "#101010"]);
  });

  it("keeps a fallback placeholder dimmer than entered text", () => {
    const { colors } = darkTheme("Dark placeholder fallback", "#1e1e2e", {
      "editor.foreground": "#cdd6f4",
      "input.placeholderForeground": "#cdd6f473",
    });
    expect(contrastRatio(colors.placeholder, colors.surfaceRaised)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(colors.placeholder, colors.canvas)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(colors.placeholder, colors.canvas)).toBeLessThan(contrastRatio(colors.text, colors.canvas));
  });

  it("moves reserved VS Code names to a non-reserved id and keeps Dark+/Light+ separate", () => {
    const darkPlus = darkTheme("Dark+", "#1e1e1e");
    expect(darkPlus.label).toBe("Dark+");
    expect(darkPlus.id).toBe("dark-vscode");
    expect(darkPlus.id).not.toBe("dark");

    const themes = pairVsCodeThemes([lightTheme("Light+", "#ffffff"), darkPlus]);
    expect(themes.map((t) => [t.id, t.label])).toEqual([
      ["light-vscode", "Light+"],
      ["dark-vscode", "Dark+"],
    ]);
  });

  it.each([
    {
      desc: "prefers a visible input background over a transparent border",
      theme: () => darkTheme("Catppuccin Mocha", "#1e1e2e", { "input.border": "#00000000", "input.background": "#313244" }),
      check: (c: ReturnType<typeof darkTheme>["colors"]) => expect(asHex(c.input)).toBe("#313244"),
    },
    {
      desc: "keeps unchecked inputs distinct from the checked action color",
      theme: () =>
        lightTheme("Gruvbox Light Soft", "#f2e5bc", {
          "button.background": "#45858880",
          "input.background": "#45858880",
          "input.border": "#928374",
        }),
      check: (c: ReturnType<typeof darkTheme>["colors"]) =>
        expect(contrastRatio(c.input, c.messageAction)).toBeGreaterThanOrEqual(1.1),
    },
    {
      desc: "skips a transparent focus border for a visible accent key",
      theme: () => darkTheme("Vitesse Dark", "#121212", { focusBorder: "#00000000", "button.background": "#4d9375" }),
      check: (c: ReturnType<typeof darkTheme>["colors"]) => {
        expect(asHex(c.accent)).toBe("#4d9375");
        expect(asHex(c.focus)).toBe("#4d9375");
        expect(contrastRatio(c.focus, c.canvas)).toBeGreaterThanOrEqual(1.1);
      },
    },
    {
      desc: "keeps focus visible against an explicit raised surface",
      theme: () =>
        darkTheme("Raised focus", "#000000", {
          focusBorder: "#111111",
          "editorWidget.background": "#111111",
          "button.background": "#4d9375",
        }),
      check: (c: ReturnType<typeof darkTheme>["colors"]) => {
        expect(contrastRatio(c.focus, c.surfaceRaised)).toBeGreaterThanOrEqual(1.1);
        expect(asHex(c.focus)).toBe("#4d9375");
      },
    },
    {
      desc: "skips a transparent button background for the action color",
      theme: () => darkTheme("Transparent button", "#121212", { focusBorder: "#4d9375", "button.background": "#00000000" }),
      check: (c: ReturnType<typeof darkTheme>["colors"]) => expect(asHex(c.messageAction)).toBe("#4d9375"),
    },
  ])("$desc", ({ theme, check }) => check(theme().colors));

  it("composites find backgrounds onto the canvas and foregrounds onto their match", () => {
    const { colors } = vsTheme(
      {
        "editor.background": "#202020",
        "editor.findMatchBackground": "#33669980",
        "editor.findMatchForeground": "#ffffffcc",
        "editor.findMatchHighlightBackground": "#ffcc0040",
        "editor.findMatchHighlightForeground": "#ffffff",
      },
      { type: "dark" },
    );
    expect([
      asHex(colors.searchMatchActiveBackground),
      asHex(colors.searchMatchActiveForeground),
      asHex(colors.searchMatchBackground),
      asHex(colors.searchMatchForeground),
    ]).toEqual(["#2a435d", "#d4d9df", "#584b18", "#ffffff"]);
  });

  it.each(["light", "dark"])("keeps missing or invalid find colours readable in %s themes", (type) => {
    const base = { "editor.background": type === "dark" ? "#101010" : "#fafafa" };
    const missing = vsTheme(base, { type }).colors;
    const invalid = vsTheme(
      {
        ...base,
        "editor.findMatchBackground": "not-a-colour",
        "editor.findMatchForeground": 42,
        "editor.findMatchHighlightBackground": null,
        "editor.findMatchHighlightForeground": "invalid",
      },
      { type },
    ).colors;
    const unreadable = vsTheme(
      {
        ...base,
        "editor.findMatchBackground": "#ffffcc",
        "editor.findMatchForeground": "#ffffff",
        "editor.findMatchHighlightBackground": "#101020",
        "editor.findMatchHighlightForeground": "#111111",
      },
      { type },
    ).colors;

    for (const colors of [missing, invalid, unreadable]) {
      expect(contrastRatio(colors.searchMatchForeground, colors.searchMatchBackground)).toBeGreaterThanOrEqual(4.5);
      expect(contrastRatio(colors.searchMatchActiveForeground, colors.searchMatchActiveBackground)).toBeGreaterThanOrEqual(4.5);
    }
    expect(invalid.searchMatchBackground).toBe(missing.searchMatchBackground);
    expect(invalid.searchMatchActiveBackground).toBe(missing.searchMatchActiveBackground);
    expect(missing.searchMatchBackground).not.toBe(missing.searchMatchActiveBackground);
    expect(missing.searchMatchBackground).not.toBe(missing.canvas);
    expect(missing.searchMatchActiveBackground).not.toBe(missing.canvas);
  });

  it("fills every role the file omits with a readable derived value", () => {
    const colors = getThemeColorsForMode(parseVsCodeThemeFile(VSCODE_DARK), "dark")!;
    for (const value of Object.values(colors)) expect(value).toMatch(/^oklch\(/);
    expect(contrastRatio(colors.text, colors.canvas)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(colors.sidebarForeground, colors.sidebar)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(colors.messageActionForeground, colors.messageAction)).toBeGreaterThanOrEqual(4.5);
  });

  it("falls back to the editor background when the type is missing or odd", () => {
    expect(vsTheme({ "editor.background": "#fdfdfd", "editor.foreground": "#202020" }, { name: "Untyped" }).appearance).toBe("light");
    expect(vsTheme({ "editor.background": "#ffffff" }, { name: "High contrast", type: "hc-light" }).appearance).toBe("light");
  });

  it.each([
    ["dark", "#282828"],
    ["light", "#ffffff"],
  ] as const)("keeps a dim status color's hue on a %s canvas instead of replacing it", (type, canvas) => {
    const theme = vsTheme(
      { "editor.background": canvas, "editorError.foreground": "#fb4934", "editorWarning.foreground": "#b57614" },
      { name: "Gruvbox", type },
    );
    for (const [role, source] of [
      ["error", "#fb4934"],
      ["warning", "#b57614"],
    ] as const) {
      const imported = oklchParts(theme.colors[role]);
      expect(contrastRatio(theme.colors[role], theme.colors.canvas)).toBeGreaterThanOrEqual(4.5);
      expect(imported.chroma).toBeGreaterThan(0.1);
      expect(Math.abs(imported.hue - oklchParts(toCanonicalThemeColor(source)!).hue)).toBeLessThan(2);
    }
  });

  it("keeps the derived status color when the file hides its own", () => {
    const theme = darkTheme("Hidden squiggles", "#101010", { "editorError.foreground": "#ff000000" });
    expect(oklchParts(theme.colors.error).chroma).toBeGreaterThan(0.1);
  });

  it("stays readable when the file replaces a surface but not its foreground", () => {
    const theme = darkTheme("Split", "#101010", {
      "editor.foreground": "#f5f5f5",
      "sideBar.background": "#fafafa",
      "terminal.background": "#fbfbfb",
    });
    expect(asHex(theme.colors.sidebar)).toBe("#fafafa");
    expect(contrastRatio(theme.colors.sidebarForeground, theme.colors.sidebar)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(theme.colors.terminalForeground, theme.colors.terminalBackground)).toBeGreaterThanOrEqual(4.5);
  });

  it("reads wide-gamut color() notation", () => {
    const theme = darkTheme("Vibrant", "color(display-p3 0.039216 0.039216 0.039216)", {
      "editor.foreground": "color(display-p3 0.980392 0.980392 0.980392)",
      focusBorder: "color(display-p3 0.308664 0.645271 1.000000)",
      "editor.selectionBackground": "color(display-p3 0.308664 0.645271 1.000000 / 0.300000)",
    });
    expect(asHex(theme.colors.canvas)).toMatch(/^#0[89ab]/);
    expect(asHex(theme.colors.text)).toMatch(/^#f[a-f0-9]/);
    const accent = asHex(theme.colors.accent);
    const [red, green, blue] = [1, 3, 5].map((i) => Number.parseInt(accent.slice(i, i + 2), 16)) as [number, number, number];
    expect(blue).toBeGreaterThan(200);
    expect(blue).toBeGreaterThan(red);
    expect(green).toBeGreaterThan(red);
  });

  it("pairs light and dark files from one family into dual-mode themes and skips ambiguous ones", () => {
    const make = (name: string, type: "light" | "dark") =>
      vsTheme(
        { "editor.background": type === "dark" ? "#101014" : "#fdfdfd", "editor.foreground": type === "dark" ? "#e6e6e6" : "#1f1f1f", focusBorder: "#69b1ff" },
        { name, type },
      );
    const paired = pairVsCodeThemes([
      make("github-dark", "dark"),
      make("github-light", "light"),
      make("github-dark-colorblind", "dark"),
      make("github-light-colorblind", "light"),
      make("github-dark-dimmed", "dark"),
    ]);
    expect(paired.map((t) => t.label)).toEqual(["Github", "Github Colorblind", "Github Dark Dimmed"]);
    const github = paired[0]!;
    expect(github.appearance).toBe("light");
    expect(asHex(getThemeColorsForMode(github, "dark")!.canvas)).toBe("#101014");
    expect(asHex(github.colors.canvas)).toBe("#fdfdfd");
    expect(getThemeColorsForMode(paired[2]!, "light")).toBeNull();

    const ambiguous = pairVsCodeThemes([
      make("solar-dark", "dark"),
      make("solar-dark-soft", "dark"),
      make("solar-light", "light"),
    ]);
    expect(ambiguous.map((t) => t.label).sort()).toEqual(["Solar", "Solar Dark Soft"]);
  });

  const darkFg = (name: string, bg: string) => darkTheme(name, bg, { "editor.foreground": "#cdd6f4" });

  it("tells same-named variants apart by their file names", () => {
    const dracula = (bg: string) => darkTheme("Dracula", bg, { "editor.foreground": "#f8f8f2" });
    const themes = resolveThemeLabelCollisions([
      { theme: dracula("#282a36"), sourceName: "dracula.json" },
      { theme: dracula("#22232e"), sourceName: "dracula-soft.json" },
    ]);
    expect(themes.map((t) => t.label)).toEqual(["Dracula", "Dracula Soft"]);
    expect(themes.map((t) => t.id)).toEqual(["dracula", "dracula-soft"]);
    expect(resolveThemeLabelCollisions([{ theme: dracula("#282a36") }, { theme: dracula("#22232e") }]).map((t) => t.label)).toEqual([
      "Dracula",
      "Dracula 2",
    ]);
  });

  it("keeps both digits of a suffix when a one-digit suffix just fits", () => {
    const name = "GitHub Dark High Contrast Deuteranopia Preview";
    const backgrounds = ["#1e1e2e", "#25203b", "#152a26", "#181825", "#11111b", "#232136", "#101014", "#24273a", "#282a36", "#22232e"];
    const themes = resolveThemeLabelCollisions(backgrounds.map((bg) => ({ theme: darkFg(name, bg) })));
    expect(themes.map((t) => t.label)).toEqual([
      name,
      ...Array.from({ length: 8 }, (_, i) => `${name} ${i + 2}`),
      "GitHub Dark High Contrast Deuteranopia Previe 10",
    ]);
    expect(new Set(themes.map((t) => t.id)).size).toBe(backgrounds.length);
  });

  it.each([
    { name: "Catppuccin Mocha High Contrast Accessible v2 🌙", numberedBase: "Catppuccin Mocha High Contrast Accessible v2" },
    { name: "İstanbul İncisi İzmir İskenderun İnegöl İpsala", numberedBase: "İstanbul İncisi İzmir İskenderun İnegöl İ" },
  ])("keeps all numbered variants of $name", ({ name, numberedBase }) => {
    const themes = resolveThemeLabelCollisions(["#1e1e2e", "#25203b", "#152a26"].map((bg) => ({ theme: darkFg(name, bg) })));
    expect(themes.map((t) => t.label)).toEqual([name, `${numberedBase} 2`, `${numberedBase} 3`]);
    expect(new Set(themes.map((t) => t.id)).size).toBe(3);
  });

  it("does not take the ID of a later theme already named with that number", () => {
    const name = "Catppuccin Mocha High Contrast Accessible Themes";
    const numberedBase = "Catppuccin Mocha High Contrast Accessible Them";
    const peer = { theme: darkFg(`${numberedBase} 2`, "#152a26") };
    const themes = resolveThemeLabelCollisions([
      ...["#1e1e2e", "#25203b"].map((bg) => ({ theme: darkFg(name, bg) })),
      peer,
    ]);
    expect(themes.map(({ label }) => label)).toEqual([name, `${numberedBase} 3`, `${numberedBase} 2`]);
    expect(themes.find(({ id }) => id === peer.theme.id)?.colors.canvas).toBe(peer.theme.colors.canvas);
  });

  it("makes the appended number reach the ID when the name already contains that number", () => {
    const name = "İzmir İzmit İznik İğdır İdil İspir İncir 2 Ö";
    const themes = resolveThemeLabelCollisions(
      ["#1e1e2e", "#25203b"].map((canvas) => ({
        theme: parseThemeFile({ version: THEME_FILE_VERSION, id: "izmir-nightfall", name, appearance: "dark", colors: { canvas } }),
      })),
    );
    expect(themes.map(({ label, id }) => [label, id])).toEqual([
      [name, "izmir-nightfall"],
      ["İzmir İzmit İznik İğdır İdil İspir İncir 2", "i-zmir-i-zmit-i-znik-i-d-r-i-dil-i-spir-i-ncir-2"],
    ]);
  });

  it("does not split a surrogate pair when truncating a 48-character theme name", () => {
    const imported = darkFg(`${"a".repeat(47)}🌙`, "#101010");
    const renamed = resolveThemeLabelCollisions([
      { theme: darkFg("Dracula", "#282a36"), sourceName: "dracula.json" },
      { theme: darkFg("Dracula", "#22232e"), sourceName: `${"b".repeat(47)}🌙.json` },
    ]);
    expect([imported.label, renamed[1]?.label]).toEqual(["a".repeat(47), "b".repeat(47)]);
  });
});
