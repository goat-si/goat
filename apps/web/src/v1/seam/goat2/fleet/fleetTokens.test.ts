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
  ["--goat2-fleet-accent", "var(--goat2-accent-blue)"],
  ["--goat2-fleet-running", "var(--goat2-accent-blue)"],
  ["--goat2-fleet-online", "#34C759"],
  ["--goat2-fleet-ok", "#059669"],
  ["--goat2-fleet-warm", "#D97706"],
  ["--goat2-fleet-hot", "#EA580C"],
  ["--goat2-danger-strong", "var(--goat2-danger)"],
] as const;

const FLEET_UI_FILES = [
  "FleetAnalysis.tsx",
  "FleetScreen.tsx",
  "FleetGraphCard.tsx",
  "FleetMachineSessionsPanel.tsx",
  "FleetMachinesTable.tsx",
  "FleetSummaryStrip.tsx",
  "FleetFilterBar.tsx",
  "FleetHostMenu.tsx",
  "FleetRaftRecoveryBanner.tsx",
] as const;

describe("Fleet semantic tokens and anti-slop guards", () => {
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

  it("leaves zero non-fallback raw hex literals in Fleet UI files", () => {
    for (const filename of FLEET_UI_FILES) {
      const source = fs.readFileSync(path.join(FLEET_DIR, filename), "utf8");
      const cleaned = stripTokenFallbacksAndComments(source);
      const rawHexes = cleaned.match(/#[0-9a-fA-F]{3,8}\b/g);
      expect(rawHexes, `${filename} contains non-fallback raw hexes: ${rawHexes?.join(", ")}`).toBeNull();
    }
  });

  it("replaces banned cyan grid and radial glows in --goat2-analysis-bg with a flat semantic surface", () => {
    const appCss = fs.readFileSync(APP_CSS_PATH, "utf8");
    const analysisBgLines = appCss
      .split("\n")
      .filter((line) => line.includes("--goat2-analysis-bg:"));

    expect(analysisBgLines.length).toBe(2);
    for (const line of analysisBgLines) {
      expect(line).not.toContain("linear-gradient");
      expect(line).not.toContain("radial-gradient");
      expect(line).toContain("var(--goat2-canvas)");
    }

    expect(appCss).toContain(".fleet-screen-content");
    expect(appCss).toContain(".fleet-analysis-grid");
    expect(appCss).toContain("container-name: fleet-analysis;");
    expect(appCss).toContain("@container fleet-analysis (min-width: 1100px)");
    expect(appCss).toContain("@container fleet-analysis (min-width: 1280px)");
    expect(appCss).toContain("[data-fleet-menu] button:focus-visible");
    expect(appCss).toContain('[data-settings-page="machines"] button:focus-visible');
  });

  it("wires all semantic fleet tokens and removes linear-gradient divider, brackets, and Mac hardcoding", () => {
    const analysis = fs.readFileSync(path.join(FLEET_DIR, "FleetAnalysis.tsx"), "utf8");
    expect(analysis).toContain("var(--goat2-fleet-accent, #0A84D6)");
    expect(analysis).toContain("var(--goat2-fleet-warm, #D97706)");
    expect(analysis).toContain("var(--goat2-fleet-hot, #EA580C)");
    expect(analysis).toContain("var(--goat2-danger-strong, #DC2626)");
    expect(analysis).toContain("var(--goat2-fleet-running, #2F80ED)");
    expect(analysis).toContain("var(--goat2-fleet-ok, #059669)");
    expect(analysis).not.toContain("${ACCENT}00");
    expect(analysis).not.toContain("linear-gradient");
    expect(analysis).toContain("var(--goat2-border)");
    expect(analysis).not.toContain("<Bracket");
    expect(analysis).not.toContain("THIS MAC");

    const screen = fs.readFileSync(path.join(FLEET_DIR, "FleetScreen.tsx"), "utf8");
    expect(screen).toContain("var(--goat2-fleet-online, #34C759)");
    expect(screen).not.toContain("maxWidth: 760");
    expect(screen).not.toContain("This Mac");

    const graphCard = fs.readFileSync(path.join(FLEET_DIR, "FleetGraphCard.tsx"), "utf8");
    expect(graphCard).toContain("var(--goat2-fleet-running, #2F80ED)");
  });
});
