// W7-3c remaining raw hex CSS tokenization regression guard:
// Verifies the remaining non-swatch UI files (`agents/AgentAvatar.tsx`, `agents/AgentDetail.tsx`,
// `v1/seam/components/RightPanelTab.tsx`, `v1/seam/goat2/face/BotFaceV1.tsx`, `v1/seam/v1-entry.css`)
// use semantic `:root` / `html.dark` tokens in `app.css` with zero raw non-fallback hex literals.
import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

const SRC_ROOT = import.meta.dirname;

function readSrc(relPath: string): string {
  return fs.readFileSync(path.join(SRC_ROOT, relPath), "utf8");
}

function stripCommentsAndVarFallbacks(source: string): string {
  return source
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .split("\n")
    .filter((line) => !line.trim().startsWith("//"))
    .join("\n")
    .replace(/var\(--goat2-[^)]+\)/g, "");
}

describe("remaining raw hex CSS tokenization (W7-3c)", () => {
  it("defines --goat2-sidebar-muted, --goat2-bot-face-eyes, --goat2-accent-blue, and --goat2-surface tokens in app.css", () => {
    const appCss = readSrc("app.css");
    const rootBlock = appCss.match(/:root\s*\{([\s\S]*?)\}/)?.[1] ?? "";
    const darkBlock = appCss.match(/html\.dark\s*\{([\s\S]*?)\}/)?.[1] ?? "";

    expect(rootBlock).toContain("--goat2-accent-blue: #356BA3;");
    expect(darkBlock).toContain("--goat2-accent-blue: #87ADD5;");

    expect(rootBlock).toContain("--goat2-surface: var(--surface-well);");
    expect(darkBlock).toContain("--goat2-surface: var(--surface-well);");

    expect(rootBlock).toContain("--goat2-sidebar-muted: #F1F1EF;");
    expect(darkBlock).toContain("--goat2-sidebar-muted: #222222;");

    // Member bot eyes stay white against colored faces in both light and dark themes.
    expect(rootBlock).toContain("--goat2-bot-face-eyes: #FFFFFF;");
    expect(darkBlock).not.toContain("--goat2-bot-face-eyes");
  });

  it("leaves zero raw non-fallback hex literals in the 5 tokenized files", () => {
    const files = [
      { path: "agents/AgentAvatar.tsx", tokens: ["var(--goat2-accent-blue, #0169CC)"] },
      // The detail header's needs-you dot is AgentRowStatus's NeedsYouDot (AgentAvatar.tsx, checked above) since
      // goat2_ts_agents_panel_render; the file keeps the zero-raw-hex rule.
      { path: "agents/AgentDetail.tsx", tokens: [] },
      { path: "v1/seam/components/RightPanelTab.tsx", tokens: ["var(--goat2-accent-blue, #0169CC)"] },
      {
        path: "v1/seam/goat2/face/BotFaceV1.tsx",
        tokens: [
          "var(--goat2-bot-face-eyes, #FFFFFF)",
          "var(--goat2-accent-blue, #0169CC)",
          "var(--goat2-surface, #FFFFFF)",
        ],
      },
      { path: "v1/seam/v1-entry.css", tokens: ["var(--goat2-sidebar-muted, #1C1C1C)"] },
    ] as const;

    for (const { path: filePath, tokens } of files) {
      const source = readSrc(filePath);
      for (const token of tokens) {
        expect(source).toContain(token);
      }
      const cleaned = stripCommentsAndVarFallbacks(source);
      const rawHexes = cleaned.match(/#[0-9a-fA-F]{3,8}\b/g);
      expect(rawHexes, `${filePath} still contains raw hex literals: ${rawHexes?.join(", ")}`).toBeNull();
    }
  });
});
