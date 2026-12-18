// @vitest-environment jsdom
import { readdirSync, readFileSync, statSync } from "node:fs";
import path from "node:path";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import {
  BotIcon,
  BrainIcon,
  Columns2Icon,
  PanelBottomIcon,
  PanelLeftCloseIcon,
  PanelLeftIcon,
  PanelRightIcon,
  RocketIcon,
  Rows3Icon,
  SparklesIcon,
  SquareSplitHorizontalIcon,
  SquareSplitVerticalIcon,
  TerminalIcon,
} from "../components/solar/index.tsx";
import * as solar from "../components/solar/solar.generated.ts";
import {
  SIDEBAR_SPINNER_STEP_MS,
  SIDEBAR_SPINNER_STEPS,
  sidebarSpinnerAngle,
} from "../components/sidebar/sidebarSpinner.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const SRC_ROOT = path.resolve(import.meta.dirname, "..");

function readWeb(relPath: string): string {
  return readFileSync(path.join(SRC_ROOT, relPath), "utf8");
}

function walkProdFiles(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const full = path.join(dir, name);
    if (statSync(full).isDirectory()) {
      if (name === "test" || name === "__tests__") continue;
      walkProdFiles(full, out);
    } else if (/\.(?:tsx?|css)$/.test(name) && !/\.test\.tsx?$/.test(name) && !name.endsWith(".d.ts")) {
      out.push(full);
    }
  }
  return out;
}

afterEach(() => {
  document.body.innerHTML = "";
});

describe("GOAT 2 Recessed Precision — Wave 3C invariants", () => {
  it("replaces weird Solar icons (command/ghost/brain/rocket/stars) with crisp geometric SVGs", () => {
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    act(() => {
      root.render(
        <>
          <TerminalIcon data-testid="terminal" />
          <BotIcon data-testid="bot" />
          <BrainIcon data-testid="brain" />
          <RocketIcon data-testid="rocket" />
          <SparklesIcon data-testid="sparkles" />
        </>,
      );
    });

    const terminalSvg = host.querySelector('[data-testid="terminal"]')!;
    const terminalPaths = [...terminalSvg.querySelectorAll("path")].map((el) => ({
      d: el.getAttribute("d"),
      sw: el.getAttribute("stroke-width"),
    }));
    expect(terminalPaths).toHaveLength(2);
    expect(terminalPaths.every((p) => p.sw === "1.5")).toBe(true);
    expect(terminalSvg.innerHTML).not.toContain(solar.command[0]?.[1]?.d ?? "__missing__");

    const solarIndex = readWeb("components/solar/index.tsx");
    expect(solarIndex).not.toContain("solar.command");
    expect(solarIndex).not.toContain("solar.ghost");
    expect(solarIndex).not.toContain("solar.brain");
    expect(solarIndex).not.toContain("solar.rocket");
    expect(solarIndex).not.toContain("solar.stars");

    const turnThreadCards = readWeb("components/chat/TurnThreadCards.tsx");
    expect(turnThreadCards).not.toContain("RocketIcon");

    act(() => root.unmount());
  });

  it("unifies all split-screen and panel SVGs onto one shared 18x16 rx=3 / 1.75px outer frame", () => {
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    act(() => {
      root.render(
        <>
          <PanelLeftIcon data-testid="panel-left" />
          <PanelLeftCloseIcon data-testid="panel-left-close" />
          <PanelRightIcon data-testid="panel-right" />
          <PanelBottomIcon data-testid="panel-bottom" />
          <Columns2Icon data-testid="columns-2" />
          <SquareSplitHorizontalIcon data-testid="split-h" />
          <SquareSplitVerticalIcon data-testid="split-v" />
          <Rows3Icon data-testid="rows-3" />
        </>,
      );
    });

    for (const id of [
      "panel-left",
      "panel-left-close",
      "panel-right",
      "panel-bottom",
      "columns-2",
      "split-h",
      "split-v",
      "rows-3",
    ]) {
      const svg = host.querySelector(`[data-testid="${id}"]`);
      expect(svg, id).not.toBeNull();
      expect(svg?.getAttribute("viewBox"), id).toBe("0 0 24 24");
      const rect = svg?.querySelector("rect");
      expect(rect?.getAttribute("x"), id).toBe("3");
      expect(rect?.getAttribute("y"), id).toBe("4");
      expect(rect?.getAttribute("width"), id).toBe("18");
      expect(rect?.getAttribute("height"), id).toBe("16");
      expect(rect?.getAttribute("rx"), id).toBe("3");
      expect(rect?.getAttribute("stroke-width"), id).toBe("1.75");
      const paths = [...(svg?.querySelectorAll("path") ?? [])];
      expect(paths.length, id).toBeGreaterThanOrEqual(1);
      for (const p of paths) {
        expect(p.getAttribute("stroke-width"), id).toBe("1.75");
      }
    }

    const threadFrameSrc = readWeb("threads/ThreadFrame.tsx");
    expect(threadFrameSrc).toContain("<PanelBottomIcon");
    expect(threadFrameSrc).toContain("<PanelRightIcon");
    expect(threadFrameSrc).not.toContain("<svg");

    act(() => root.unmount());
  });

  it("enforces Wave 3C CSS cleanup: --hairline-width wiring, zero box-shadow transitions, opaque default glass, no shine, no blockquote side stripe, gated Fleet, and >=12px tokens", () => {
    const appCss = readWeb("app.css");
    expect(appCss).toContain("var(--hairline-width");
    expect(appCss).not.toMatch(/transition:[^;]*box-shadow/);
    expect(appCss).not.toMatch(/font-size:\s*(?:[0-9]|1[01])(?:\.[0-9]+)?px/);

    const liftCss = readWeb("lift-entry.css");
    expect(liftCss).not.toMatch(/transition-property:[^;]*box-shadow/);

    const indexCss = readWeb("index.css");
    expect(indexCss).not.toContain("live-tool-shine");
    expect(indexCss).not.toContain("@custom-variant redesign");
    expect(indexCss).not.toContain("[data-redesign]");
    expect(indexCss).not.toMatch(/transition:[^;]*box-shadow/);
    expect(indexCss).not.toContain("border-inline-start: 2px solid");
    expect(indexCss).toContain("--text-sm: max(12px, 0.875rem);");
    expect(indexCss).toContain("--text-xs: max(12px, 0.75rem);");
    expect(indexCss).toContain("--text-2xs: max(12px, 0.75rem);");
    expect(indexCss).toContain("--text-3xs: max(12px, 0.75rem);");
    expect(indexCss).toContain("--text-work-log: max(12px, 0.78125rem);");
    expect(indexCss).toContain(".fleet-graph:not([data-paused]) svg:not([data-paused]) .fleet-breathe");
    expect(indexCss).toContain(".fleet-graph:not([data-paused]) svg:not([data-paused]) .fleet-ring");
    // Ensure index.css default glass utilities never ship default blur (v1-css-scope-safe).
    const glassSlice = indexCss.slice(
      indexCss.indexOf("@utility surface-glass"),
      indexCss.indexOf("@utility topbar-scroll-fade"),
    );
    expect(glassSlice).not.toContain("backdrop-filter: blur(");

    // Preserve timeline rowVisibility.css content-visibility optimization.
    const rowVis = readWeb("timeline/rowVisibility.css");
    expect(rowVis).toContain("content-visibility: auto;");
  });

  it("removes transition-all, standing will-change, and box-shadow transitions from UI primitives", () => {
    const dialogStyles = readWeb("components/ui/dialog-styles.ts");
    expect(dialogStyles).not.toContain("transition-all");
    expect(dialogStyles).not.toContain("will-change");

    for (const rel of [
      "components/ui/checkbox.tsx",
      "components/ui/switch.tsx",
      "components/ui/textarea.tsx",
      "components/ui/toggle.tsx",
      "components/ui/radio-group.tsx",
    ]) {
      const src = readWeb(rel);
      expect(src, rel).not.toContain("transition-shadow");
      expect(src, rel).not.toContain("box-shadow");
      expect(src, rel).not.toContain("transition-all");
      expect(src, rel).not.toContain("will-change");
    }
  });

  it("removes all remaining legacy redesign: utility classes and redesignEnabled branches in web prod files", () => {
    const hits: string[] = [];
    for (const full of walkProdFiles(SRC_ROOT)) {
      const text = readFileSync(full, "utf8");
      if (text.includes("redesign:") || text.includes("redesignEnabled")) {
        hits.push(path.relative(SRC_ROOT, full));
      }
    }
    expect(hits).toEqual([]);
  });

  it("aligns sidebarSpinner to 80ms (12 x 30deg) discrete steps, raises SurfacePopoutChrome pill to 12px, and types connecting face state", () => {
    expect(SIDEBAR_SPINNER_STEP_MS).toBe(80);
    expect(SIDEBAR_SPINNER_STEPS).toBe(12);
    expect(sidebarSpinnerAngle(0)).toBe(0);
    expect(sidebarSpinnerAngle(79)).toBe(0);
    expect(sidebarSpinnerAngle(80)).toBe(30);
    expect(sidebarSpinnerAngle(480)).toBe(180);
    expect(sidebarSpinnerAngle(960)).toBe(0);

    const popoutChrome = readWeb("popout/SurfacePopoutChrome.tsx");
    expect(popoutChrome).not.toContain("fontSize: 11.5");
    expect(popoutChrome).toContain("fontSize: 12");

    const screenTypes = readWeb("surfaces.screens.types.ts");
    expect(screenTypes).toContain('"connecting"');
  });
});
