// Dark-mode surface regression guard (P1 hotfix after Wave 6-W3):
// Verifies theme-token architecture at source (zero `html.dark ... !important` band-aids,
// zero un-tokenized light hexes in Rail, Sidebar, TopBar, ThreadFrame, ThreadMode,
// V1ThreadComposer, ComposerPromptEditor, and ModelChip).
import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

const SRC_ROOT = path.resolve(import.meta.dirname, "..");

function readSrc(relPath: string): string {
  return fs.readFileSync(path.join(SRC_ROOT, relPath), "utf8");
}

function paperPartFiles(): string[] {
  const boards = fs.readdirSync(path.join(SRC_ROOT, "paper", "parts")).filter((name) => name.endsWith(".tsx")).sort();
  return ["paper/parts.tsx", ...boards.map((name) => "paper/parts/" + name)];
}

function stripTokenFallbacksAndComments(source: string): string {
  return source
    .split("\n")
    .filter((line) => {
      const trimmed = line.trim();
      return !trimmed.startsWith("//") && !trimmed.startsWith("*") && !trimmed.startsWith("/*");
    })
    .join("\n")
    .replace(/var\(--goat2-[^)]+\)/g, "");
}

describe("dark mode surface tokens", () => {
  it("defines harmonized v1 dark tokens in app.css with zero html.dark !important overrides", () => {
    const appCss = readSrc("app.css");
    const darkBlockMatch = appCss.match(/html\.dark\s*\{([\s\S]*?)\}/);
    expect(darkBlockMatch).not.toBeNull();
    const darkBlock = darkBlockMatch![1] ?? "";

    // Recessed Precision dark hierarchy (DESIGN.md §2.1-§2.2): Shell #0B0B0D -> Sidebar #101013 -> Well #16171A,
    // Recessed Code Well #101114, Surface #24262C, Composer #2B2E35, 100% Opaque Overlay #363940.
    for (const token of [
      "--surface-shell: #0B0B0D;",
      "--surface-sidebar: #101013;",
      "--surface-well: #16171A;",
      "--surface-code-well: #101114;",
      "--surface-bevel-outer: #24262C;",
      "--surface-bevel-inner: #2B2E35;",
      "--surface-popover: #363940;",
      "--goat2-bg: #0B0B0D;",
      "--goat2-canvas: #16171A;",
      "--goat2-rail: #0B0B0D;",
      "--goat2-sidebar: var(--surface-sidebar);",
      "--goat2-composer: #2B2E35;",
      "--goat2-popover: #363940;",
      "--goat2-ink: #F1F2F5;",
      "--goat2-muted: #BCC2CF;",
      "--goat2-faint: #9BA3B3;",
    ]) {
      expect(darkBlock).toContain(token);
    }

    // Ruling: zero `html.dark ... !important` band-aid overrides anywhere in app.css.
    const htmlDarkImportant = /html\.dark[^{]*\{[^}]*!important/gs;
    expect(appCss.match(htmlDarkImportant)).toBeNull();

    // Never match v1's `[data-sidebar="menu-button"]` / `[data-sidebar="trigger"]` with an unscoped `[data-sidebar]` rule.
    expect(appCss).not.toMatch(/\[data-sidebar\](?!=)/);
  });

  it("keeps the lifted dark ladder in order with AA text on every surface, and the lifted v1 tokens on the same ladder", () => {
    const appCss = readSrc("app.css");
    const darkBlock = appCss.match(/html\.dark\s*\{([\s\S]*?)\}/)?.[1] ?? "";
    const token = (block: string, name: string) => {
      const value = block.match(new RegExp(`${name}:\\s*(#[0-9A-Fa-f]{6});`))?.[1];
      if (!value) throw new Error(`missing ${name}`);
      return value.toLowerCase();
    };
    const channel = (value: number) => { const c = value / 255; return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; };
    const luminance = (hex: string) => {
      const [r, g, b] = [1, 3, 5].map((i) => channel(parseInt(hex.slice(i, i + 2), 16))) as [number, number, number];
      return 0.2126 * r + 0.7152 * g + 0.0722 * b;
    };
    const contrast = (a: string, b: string) => { const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number]; return (hi + 0.05) / (lo + 0.05); };

    const ladder = ["--surface-shell", "--surface-sidebar", "--surface-well", "--surface-bevel-outer", "--surface-bevel-inner", "--surface-popover", "--goat2-bot-bubble-user"].map((name) => [name, token(darkBlock, name)] as const);
    for (let i = 1; i < ladder.length; i++) {
      expect(luminance(ladder[i]![1]), `${ladder[i]![0]} above ${ladder[i - 1]![0]}`).toBeGreaterThan(luminance(ladder[i - 1]![1]));
    }
    // Recessed code well (#101114) sits recessed below the #16171A workspace well while staying above the #0B0B0D shell.
    expect(luminance(token(darkBlock, "--surface-code-well"))).toBeLessThan(luminance(token(darkBlock, "--surface-well")));
    expect(luminance(token(darkBlock, "--surface-code-well"))).toBeGreaterThan(luminance(token(darkBlock, "--surface-shell")));
    const surfaces = [...ladder.slice(2), ["--surface-code-well", token(darkBlock, "--surface-code-well")] as const];
    for (const [name, surface] of surfaces) {
      expect(contrast(token(darkBlock, "--fg-primary"), surface), `primary on ${name}`).toBeGreaterThanOrEqual(9);
      expect(contrast(token(darkBlock, "--fg-secondary"), surface), `secondary on ${name}`).toBeGreaterThanOrEqual(5.5);
      expect(contrast(token(darkBlock, "--fg-muted"), surface), `muted on ${name}`).toBeGreaterThanOrEqual(4.5);
    }
    // Faint text (#9BA3B3): AA on the canvas, composer, and #363940 dark overlay (4.56:1 min).
    for (const name of ["--surface-well", "--goat2-composer", "--surface-popover"]) {
      expect(contrast(token(darkBlock, "--fg-faint"), token(darkBlock, name)), `faint on ${name}`).toBeGreaterThanOrEqual(4.5);
    }

    // The lifted v1 stylesheet paints the timeline, cards, code and its sidebar from its own dark tokens: the same ladder.
    const indexCss = readSrc("index.css");
    const v1Dark = indexCss.slice(indexCss.indexOf("  @variant dark {\n    color-scheme: dark;"));
    const v1Block = v1Dark.slice(0, v1Dark.indexOf("\n  }\n"));
    expect(token(v1Block, "--background")).toBe(token(darkBlock, "--surface-well"));
    expect(token(v1Block, "--code-background")).toBe(token(darkBlock, "--surface-code-well"));
    expect(token(v1Block, "--goat-composer-fill")).toBe(token(darkBlock, "--goat2-composer"));
    expect(token(v1Block, "--popover")).toBe(token(darkBlock, "--surface-popover"));
    expect(token(v1Block, "--sidebar")).toBe(token(darkBlock, "--surface-sidebar"));
    expect(token(v1Block, "--placeholder")).toBe(token(darkBlock, "--fg-faint"));
  });

  it("aligns thread sidebar [data-v1] boundaries with semantic sidebar tokens in lift-entry.css", () => {
    const entryCss = readSrc("lift-entry.css");
    expect(entryCss).toContain("[data-v1][data-thread-sidebar-header]:is(.dark, .dark *)");
    expect(entryCss).toContain("[data-v1][data-thread-sidebar-list]:is(.dark, .dark *)");
    expect(entryCss).toContain("--background: var(--goat2-sidebar);");
    expect(entryCss).toContain("--card: var(--goat2-sidebar);");
    expect(entryCss).toContain("--accent: var(--goat2-surface-muted);");
    expect(entryCss).toContain("--muted: var(--goat2-sidebar-muted, #1C1C1C);");
    expect(entryCss).not.toMatch(/background-color:\s*#FFFFFF/i);
    expect(entryCss).not.toMatch(/color:\s*#111113/i);
  });

  it("uses theme tokens instead of un-tokenized light hexes across core chrome, thread, composer, and model picker files", () => {
    const forbiddenNeutralLightHex =
      /#(?:ffffff|fafafa|f7f7f7|f7f7f8|f3f3f3|f2f2f3|f0f0f0|ededed|ececec|ececee|e9e9ec|e8e8e8|e2e2e2|dfdfdf|dadada|d9d9d9|dcdce0|bdbdbd|8f8f8f|8a8a90|747474|5d5d5d|5e5e64|111113|0d0d0d|0b0b0c)\b/gi;

    const checkedFiles = [
      ...paperPartFiles(),
      "shell/TopBar.tsx",
      "threads/ThreadFrame.tsx",
      "threads/ThreadMode.tsx",
      "threads/thread-mode/ThreadColumn.tsx",
      "threads/thread-mode/useMainComposerBridge.tsx",
      "threads/thread-mode/remotePending.tsx",
      "threads/thread-mode/agentsPanel.tsx",
      "threads/StatusBanners.tsx",
      "threads/ContextUsageRing.tsx",
      "providers/ModelChip.tsx",
      "providers/ModelPickerPanel.tsx",
      "providers/ComposerEffortPopover.tsx",
      "providers/ProviderDetail.tsx",
      "composer/V1ThreadComposer.tsx",
      "composer/ComposerPromptEditor.tsx",
      "App.tsx",
      "app/AppRoot.tsx",
      "app/Workspace.tsx",
      "app/workspaceParts.tsx",
      "app/rail.tsx",
      "app/hostedGate.tsx",
      "app/BotChat.tsx",
    ];

    for (const file of checkedFiles) {
      const cleaned = stripTokenFallbacksAndComments(readSrc(file));
      const matches = cleaned.match(forbiddenNeutralLightHex);
      expect(matches, `${file} still contains un-tokenized light hexes: ${matches?.join(", ")}`).toBeNull();
    }

    const providerDetail = stripTokenFallbacksAndComments(readSrc("providers/ProviderDetail.tsx"));
    expect(providerDetail).not.toMatch(/#F4F7FE|#F2C9C9/i);
  });

  it("wires semantic theme classes/vars on ThreadFrame, V1ThreadComposer, ComposerPromptEditor, and ModelChip", () => {
    const threadFrame = readSrc("threads/ThreadFrame.tsx");
    expect(threadFrame).toContain("var(--surface-shell)");
    expect(threadFrame).toContain("var(--surface-sidebar)");
    expect(threadFrame).toContain("var(--surface-well)");
    expect(threadFrame).toContain("var(--shell-rim)");
    expect(threadFrame).toContain("var(--well-rim)");
    expect(threadFrame).toContain("data-workspace-bg");
    expect(threadFrame).not.toContain("data-bottom-merge-fade");

    const parts = paperPartFiles().map(readSrc).join("\n");
    expect(parts).toContain("var(--surface-shell)");
    expect(parts).toContain("var(--surface-sidebar)");
    expect(parts).toContain("var(--surface-well)");
    expect(parts).toContain("var(--shell-rim)");
    expect(parts).toContain("var(--well-rim)");
    expect(parts).not.toContain("data-bottom-merge-fade");
    expect(parts).toContain("var(--goat2-composer, #FFFFFF)");

    const composer = readSrc("composer/V1ThreadComposer.tsx");
    expect(composer).toContain('backgroundColor: "transparent"');

    const editor = readSrc("composer/ComposerPromptEditor.tsx");
    expect(editor).toContain("text-foreground");
    expect(editor).toContain("text-muted-foreground");
    expect(editor).not.toContain("text-[#0D0D0D]");
    expect(editor).not.toContain("text-[#5D5D5D]");

    const modelChip = readSrc("providers/ModelChip.tsx");
    expect(modelChip).toContain("var(--goat2-surface-muted, #F3F3F3)");
    // Composer controls v23: the picker tray, raised card and effort popover take their surfaces from theme tokens.
    const composerControls = readSrc("providers/composerControls.css");
    expect(composerControls).toContain("background-color: var(--surface-popover);");
    expect(composerControls).toContain("background-color: var(--surface-bevel-outer);");
    expect(composerControls).not.toMatch(/#[0-9A-Fa-f]{3,8}\b/);
  });
});
