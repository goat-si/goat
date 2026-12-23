// W7-3c remaining raw hex CSS tokenization regression guard:
// Verifies the remaining non-swatch UI files (`agents/AgentAvatar.tsx`, `agents/AgentDetail.tsx`,
// `components/RightPanelTab.tsx`, `face/BotFaceV1.tsx`, `lift-entry.css`)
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

    expect(rootBlock).toContain("--goat2-accent-blue: #115EA6;");
    expect(darkBlock).toContain("--goat2-accent-blue: #83C1FF;");

    expect(rootBlock).toContain("--goat2-surface: #FBFCFD;");
    expect(darkBlock).toContain("--goat2-surface: #16171A;");

    expect(rootBlock).toContain("--goat2-sidebar-muted: #EFF1F5;");
    expect(darkBlock).toContain("--goat2-sidebar-muted: #24262C;");

    // Member bot eyes stay white against colored faces in both light and dark themes.
    expect(rootBlock).toContain("--goat2-bot-face-eyes: #FFFFFF;");
    expect(darkBlock).not.toContain("--goat2-bot-face-eyes");
  });

  it("leaves zero raw non-fallback hex literals in the 6 tokenized files", () => {
    const files = [
      { path: "agents/AgentAvatar.tsx", tokens: ["var(--goat2-accent-blue, #0169CC)"] },
      // The detail header's needs-you dot is AgentRowStatus's NeedsYouDot (AgentAvatar.tsx, checked above) since
      // goat2_ts_agents_panel_render; the file keeps the zero-raw-hex rule.
      { path: "agents/AgentDetail.tsx", tokens: [] },
      { path: "components/RightPanelTab.tsx", tokens: ["var(--goat2-accent-blue, #0169CC)"] },
      {
        path: "face/BotFaceV1.tsx",
        tokens: [
          "var(--signal-needs, var(--goat2-accent-blue, #115EA6))",
          "var(--face-surface, var(--goat2-surface, #FFFFFF))",
        ],
      },
      { path: "face/MemberFace.tsx", tokens: ["var(--goat2-bot-face-eyes, #FFFFFF)"] },
      { path: "lift-entry.css", tokens: ["var(--goat2-sidebar-muted, #1C1C1C)"] },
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
