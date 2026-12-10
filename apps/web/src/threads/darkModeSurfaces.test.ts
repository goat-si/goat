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

    // Shell aliases and the dark default must stay in sync across workspace boundaries.
    for (const token of [
      "--surface-shell: #222222;",
      "--surface-sidebar: #1B1B1B;",
      "--surface-well: #151515;",
      "--goat2-bg: var(--surface-shell);",
      "--goat2-canvas: var(--surface-well);",
      "--goat2-rail: var(--surface-shell);",
      "--goat2-sidebar: var(--surface-sidebar);",
      "--goat2-composer: var(--surface-bevel-inner);",
      "--goat2-popover: var(--surface-popover);",
      "--goat2-ink: var(--fg-primary);",
      "--goat2-muted: var(--fg-muted);",
    ]) {
      expect(darkBlock).toContain(token);
    }

    // Ruling: zero `html.dark ... !important` band-aid overrides anywhere in app.css.
    const htmlDarkImportant = /html\.dark[^{]*\{[^}]*!important/gs;
    expect(appCss.match(htmlDarkImportant)).toBeNull();

    // Never match v1's `[data-sidebar="menu-button"]` / `[data-sidebar="trigger"]` with an unscoped `[data-sidebar]` rule.
    expect(appCss).not.toMatch(/\[data-sidebar\](?!=)/);
  });

  it("aligns thread sidebar [data-v1] boundaries with semantic sidebar tokens in v1-entry.css", () => {
    const entryCss = readSrc("v1/seam/v1-entry.css");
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
      "providers/ProviderDetail.tsx",
      "v1/seam/goat2/composer/V1ThreadComposer.tsx",
      "v1/seam/goat2/composer/ComposerPromptEditor.tsx",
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

    const composer = readSrc("v1/seam/goat2/composer/V1ThreadComposer.tsx");
    expect(composer).toContain('backgroundColor: "transparent"');

    const editor = readSrc("v1/seam/goat2/composer/ComposerPromptEditor.tsx");
    expect(editor).toContain("text-foreground");
    expect(editor).toContain("text-muted-foreground");
    expect(editor).not.toContain("text-[#0D0D0D]");
    expect(editor).not.toContain("text-[#5D5D5D]");

    const modelChip = readSrc("providers/ModelChip.tsx");
    expect(modelChip).toContain("var(--goat2-surface-muted, #F3F3F3)");
    expect(modelChip).toContain("var(--goat2-popover, #FFFFFF)");
  });
});
