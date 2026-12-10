// W7-3c Slice 6 regression guard:
// Verifies the 3 single-hex files (`fleet/machineActions.tsx`, `settings/ProjectsSettingsPage.tsx`,
// `v1/seam/goat2/sidebar/sidebar.css`) use exact same-hex `:root`-only tokens in `app.css`
// with no `html.dark` overrides (0 px visual diff in both Light and Dark modes).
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
  const TOKENS = [
    { name: "--goat2-danger-strong", hex: "var(--goat2-danger)" },
    { name: "--goat2-danger-text", hex: "var(--goat2-danger)" },
    { name: "--goat2-status-live", hex: "#00bc7d" },
  ] as const;

  it("defines exact same-hex :root tokens in app.css with no html.dark overrides", () => {
    const appCss = readSrc("app.css");
    const rootBlock = appCss.match(/:root\s*\{([\s\S]*?)\}/)?.[1] ?? "";
    const darkBlock = appCss.match(/html\.dark\s*\{([\s\S]*?)\}/)?.[1] ?? "";
    const darkHighContrastBlock = appCss.match(/html\.dark\[data-high-contrast="true"\]\s*\{([\s\S]*?)\}/)?.[1] ?? "";

    expect(rootBlock.length).toBeGreaterThan(0);
    expect(darkBlock.length).toBeGreaterThan(0);

    for (const { name, hex } of TOKENS) {
      expect(rootBlock).toContain(`${name}: ${hex};`);
      expect(darkBlock).not.toContain(name);
      expect(darkHighContrastBlock).not.toContain(name);
    }
  });

  it("leaves zero raw non-fallback hex literals in the 3 single-hex files", () => {
    const files = [
      { path: "fleet/machineActions.tsx", token: "var(--goat2-danger-strong, #DC2626)" },
      { path: "settings/ProjectsSettingsPage.tsx", token: "var(--goat2-danger-text, #b42318)" },
      { path: "v1/seam/goat2/sidebar/sidebar.css", token: "var(--goat2-status-live, #00bc7d)" },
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
