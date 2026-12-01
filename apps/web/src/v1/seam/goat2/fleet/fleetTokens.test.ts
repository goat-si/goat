import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

const FLEET_DIR = import.meta.dirname;
const APP_CSS_PATH = path.resolve(FLEET_DIR, "../../../../app.css");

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

const EXPECTED_ROOT_TOKENS = [
  ["--goat2-fleet-accent", "#0A84D6"],
  ["--goat2-fleet-running", "#2F80ED"],
  ["--goat2-fleet-online", "#34C759"],
  ["--goat2-fleet-ok", "#059669"],
  ["--goat2-fleet-warm", "#D97706"],
  ["--goat2-fleet-hot", "#EA580C"],
  ["--goat2-danger-strong", "#DC2626"],
] as const;

describe("Fleet W7-3c CSS tokens", () => {
  it("defines exact same-hex :root tokens in app.css with no html.dark overrides", () => {
    const appCss = fs.readFileSync(APP_CSS_PATH, "utf8");
    const rootBlock = appCss.match(/:root\s*\{([\s\S]*?)\}/)?.[1] ?? "";
    const darkBlock = appCss.match(/html\.dark\s*\{([\s\S]*?)\}/)?.[1] ?? "";

    expect(rootBlock.length).toBeGreaterThan(0);
    expect(darkBlock.length).toBeGreaterThan(0);

    for (const [token, hex] of EXPECTED_ROOT_TOKENS) {
      expect(rootBlock).toContain(`${token}: ${hex};`);
      expect(darkBlock).not.toContain(`${token}:`);
    }
  });

  it("leaves zero non-fallback raw hex literals in FleetAnalysis.tsx and FleetScreen.tsx", () => {
    for (const filename of ["FleetAnalysis.tsx", "FleetScreen.tsx"]) {
      const source = fs.readFileSync(path.join(FLEET_DIR, filename), "utf8");
      const cleaned = stripTokenFallbacksAndComments(source);
      const rawHexes = cleaned.match(/#[0-9a-fA-F]{3,8}\b/g);
      expect(rawHexes, `${filename} contains non-fallback raw hexes: ${rawHexes?.join(", ")}`).toBeNull();
    }
  });

  it("wires all semantic fleet tokens and uses a flat border hairline divider (FE-GRADIENT-STRIPE-01)", () => {
    const analysis = fs.readFileSync(path.join(FLEET_DIR, "FleetAnalysis.tsx"), "utf8");
    expect(analysis).toContain("var(--goat2-fleet-accent, #0A84D6)");
    expect(analysis).toContain("var(--goat2-fleet-warm, #D97706)");
    expect(analysis).toContain("var(--goat2-fleet-hot, #EA580C)");
    expect(analysis).toContain("var(--goat2-danger-strong, #DC2626)");
    expect(analysis).toContain("var(--goat2-fleet-running, #2F80ED)");
    expect(analysis).toContain("var(--goat2-fleet-ok, #059669)");
    expect(analysis).not.toContain("${ACCENT}00");
    expect(analysis).not.toContain("linear-gradient(");
    expect(analysis).toContain("var(--goat2-border)");

    const screen = fs.readFileSync(path.join(FLEET_DIR, "FleetScreen.tsx"), "utf8");
    expect(screen).toContain("var(--goat2-fleet-online, #34C759)");
    expect(screen).toContain("var(--goat2-fleet-running, #2F80ED)");
  });
});
