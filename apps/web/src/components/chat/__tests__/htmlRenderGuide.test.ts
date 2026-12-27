// The html.render guide (the agent's on-demand chart-json and live-html spec) must describe only shapes the renderers
// accept: a chart the guide teaches has to parse, and a tab markup it promises to auto-follow has to be one the live
// visual shell tracks (a tab list container holding the triggers).
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { parseChartJson } from "@goat2/client/runtime/shared/chartJson";
import { describe, expect, it } from "vitest";

const registry = JSON.parse(
  readFileSync(fileURLToPath(new URL("../../../../../../crates/goat2-host-mcp-catalog/src/registry.json", import.meta.url)), "utf8"),
) as ReadonlyArray<{ readonly path: string; readonly guide?: string }>;
const guide = registry.find((entry) => entry.path === "html.render")?.guide ?? "";

describe("html.render guide matches the Visualize renderers", () => {
  it("documents values series for category charts and points series for scatter, and both parse", () => {
    expect(guide).toContain("series?:[{name,values,color?}]");
    expect(guide).toContain("scatter: series:[{name,points:[[x,y]]}]");
    expect(guide).not.toContain("values|points");
    for (const type of ["bar", "grouped-bar", "stacked-bar", "line", "area", "pie", "donut"]) {
      const parsed = parseChartJson(JSON.stringify({ type, labels: ["a", "b"], series: [{ name: "S", values: [1, 2] }] }));
      expect(parsed.ok, type).toBe(true);
    }
    const scatter = parseChartJson(JSON.stringify({ type: "scatter", series: [{ name: "S", points: [[1, 2], [3, 4]] }] }));
    expect(scatter.ok).toBe(true);
  });

  it("names the tab list containers the streaming auto-follow tracks", () => {
    expect(guide).toContain("[role='tab'][aria-controls]` triggers inside .nav.nav-pills or [role='tablist']");
  });
});
