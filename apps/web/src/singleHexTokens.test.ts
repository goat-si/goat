// W7-3c Slice 6 regression guard:
// Verifies the 3 single-hex files (`fleet/machineActions.tsx`, `settings/ProjectsSettingsPage.tsx`,
// `sidebar/sidebar.css`) read `app.css` tokens. `--goat2-danger-strong` stays a `:root`-only hex; since #5344
// `--goat2-danger-text` and `--goat2-status-live` have dark and high-contrast overrides for text contrast.
import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { SECURITY_RED } from "./fleet/machineActions.tsx";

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

describe("single-hex :root CSS tokens (W7-3c Slice 6)", () => {
  it("defines the three tokens in app.css with the #5344 dark and high-contrast overrides", () => {
    const appCss = readSrc("app.css");
    const block = (selector: RegExp) => appCss.match(selector)?.[1] ?? "";
    const rootBlock = block(/:root\s*\{([\s\S]*?)\}/);
    const darkBlock = block(/html\.dark\s*\{([\s\S]*?)\}/);
    const highContrastBlock = block(/html\[data-high-contrast="true"\]\s*\{([\s\S]*?)\}/);
    const darkHighContrastBlock = block(/html\.dark\[data-high-contrast="true"\]\s*\{([\s\S]*?)\}/);

    for (const themeBlock of [rootBlock, darkBlock, highContrastBlock, darkHighContrastBlock]) {
      expect(themeBlock.length).toBeGreaterThan(0);
    }

    // Light values.
    expect(rootBlock).toContain("--goat2-danger-strong: #DC2626;");
    expect(rootBlock).toContain("--goat2-danger-text: #b42318;");
    expect(rootBlock).toContain("--goat2-status-live: var(--goat2-status-ready);");

    // --goat2-danger-strong has no theme overrides.
    for (const themeBlock of [darkBlock, highContrastBlock, darkHighContrastBlock]) {
      expect(themeBlock).not.toContain("--goat2-danger-strong:");
    }

    // Dark and high-contrast danger text and live status (#5344).
    expect(darkBlock).toContain("--goat2-danger-text: var(--goat2-danger);");
    expect(darkBlock).toContain("--goat2-status-live: var(--goat2-status-ready);");
    expect(highContrastBlock).toContain(
      "--goat2-danger-text: color-mix(in srgb, var(--goat2-danger-strong) 70%, var(--goat2-ink));",
    );
    expect(highContrastBlock).toContain("--goat2-status-live: var(--goat2-status-ready);");
    expect(darkHighContrastBlock).toContain("--goat2-danger-text: var(--goat2-danger);");
    expect(darkHighContrastBlock).toContain("--goat2-status-live: var(--goat2-status-ready);");
  });

  it("leaves zero raw non-fallback hex literals in the 3 single-hex files", () => {
    const files = [
      { path: "fleet/machineActions.tsx", token: "var(--goat2-danger-strong, #DC2626)" },
      { path: "settings/ProjectsSettingsPage.tsx", token: "var(--goat2-danger-text, #b42318)" },
      { path: "sidebar/sidebar.css", token: "var(--goat2-status-live, #00bc7d)" },
    ] as const;

    for (const { path: filePath, token } of files) {
      const source = readSrc(filePath);
      expect(source).toContain(token);
      const cleaned = stripCommentsAndVarFallbacks(source);
      const rawHexes = cleaned.match(/#[0-9a-fA-F]{3,8}\b/g);
      expect(rawHexes, `${filePath} still contains raw hex literals: ${rawHexes?.join(", ")}`).toBeNull();
    }

    expect(SECURITY_RED).toBe("var(--goat2-danger-strong, #DC2626)");
  });
});
