import "../app.css";
import "../index.css";
import "../lift-entry.css";
import "./sidebar.css";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page } from "vitest/browser";
import { applyHostThemeMode, __resetThemeStoreForTests } from "../hooks/useTheme";
import { TooltipProvider } from "../components/ui/tooltip";
import { Goat2SidebarLaunchGroup, type LaunchDotState } from "./Goat2SidebarLaunchGroup.tsx";

const DOT_STATES: readonly LaunchDotState[] = [
  "working",
  "finished",
  "finished",
  "finished",
  "finished",
  "finished",
  "finished",
  "finished",
];

const ATTENTION_DOT_STATES: readonly LaunchDotState[] = [
  "attention",
  "working",
  "finished",
  "finished",
  "finished",
  "finished",
  "finished",
  "finished",
];

for (const theme of ["light", "dark"] as const) {
  it(`keeps leading active dots visible instead of clipping the left edge when narrow (${theme})`, async () => {
    await page.viewport(360, 220);
    applyHostThemeMode(theme);
    const host = document.createElement("div");
    host.setAttribute("data-v1", "");
    host.style.cssText = "padding:16px;background:var(--sidebar);color:var(--sidebar-foreground);";
    document.body.append(host);
    const root = createRoot(host);
    const summary = {
      count: 1167,
      running: 1,
      attention: 0,
      states: ["working", "finished", "finished", "finished", "finished", "finished", "finished", "finished"] as const,
      dotStates: DOT_STATES,
    };
    const attentionSummary = {
      count: 1167,
      running: 1,
      attention: 1,
      states: ["attention", "working", "finished", "finished", "finished", "finished", "finished", "finished"] as const,
      dotStates: ATTENTION_DOT_STATES,
    };
    try {
      root.render(
        <TooltipProvider>
          <div data-goat2-thread-list="" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <div data-narrow-box="" style={{ width: 168 }}>
              <Goat2SidebarLaunchGroup depth={0} parentKey="narrow" summary={summary} expanded={false} onToggle={() => {}} />
            </div>
            <div data-narrow-attention-box="" style={{ width: 168 }}>
              <Goat2SidebarLaunchGroup depth={0} parentKey="narrow-attention" summary={attentionSummary} expanded={false} onToggle={() => {}} />
            </div>
            <div data-wide-box="" style={{ width: 280 }}>
              <Goat2SidebarLaunchGroup depth={0} parentKey="wide" summary={summary} expanded={false} onToggle={() => {}} />
            </div>
          </div>
        </TooltipProvider>,
      );

      await expect.poll(() => host.querySelector('[data-narrow-box] [data-launch-dot-legend]')).not.toBeNull();
      await document.fonts.ready;

      const narrowLegend = host.querySelector<HTMLElement>('[data-narrow-box] [data-launch-dot-legend]')!;
      const narrowDots = [...narrowLegend.querySelectorAll<HTMLElement>("[data-launch-dot-state]")];
      const narrowActiveDot = narrowDots[0]!;
      const narrowLastDot = narrowDots[narrowDots.length - 1]!;
      const legendRect = narrowLegend.getBoundingClientRect();
      const activeRect = narrowActiveDot.getBoundingClientRect();
      const totalDotsSpan = narrowLastDot.getBoundingClientRect().right - activeRect.left;

      // Ensure the narrow box actually clips the 8-dot strip horizontally (works for both left-clip and right-clip).
      expect(totalDotsSpan).toBeGreaterThan(legendRect.width - 4);

      // The leading active (blue) dot must stay completely inside the left edge when clipped.
      expect(activeRect.left).toBeGreaterThanOrEqual(legendRect.left + 3);
      expect(activeRect.right).toBeLessThanOrEqual(legendRect.right + 0.5);

      // Same when both needs-you (amber) and running (blue) lead the dot strip.
      const attnLegend = host.querySelector<HTMLElement>('[data-narrow-attention-box] [data-launch-dot-legend]')!;
      const attnDots = [...attnLegend.querySelectorAll<HTMLElement>("[data-launch-dot-state]")];
      const attnDot = attnDots[0]!;
      const attnWorkingDot = attnDots[1]!;
      const attnLegendRect = attnLegend.getBoundingClientRect();
      expect(attnDots[attnDots.length - 1]!.getBoundingClientRect().right - attnDot.getBoundingClientRect().left).toBeGreaterThan(attnLegendRect.width - 4);
      expect(attnDot.getBoundingClientRect().left).toBeGreaterThanOrEqual(attnLegendRect.left + 3);
      expect(attnWorkingDot.getBoundingClientRect().left).toBeGreaterThanOrEqual(attnLegendRect.left + 3);

      // On a wide sidebar, all 8 dots fit cleanly and remain right-aligned via ml-auto.
      const wideLegend = host.querySelector<HTMLElement>('[data-wide-box] [data-launch-dot-legend]')!;
      const wideButton = host.querySelector<HTMLElement>('[data-wide-box] [data-launch-group-control]')!;
      const wideLastDot = wideLegend.querySelectorAll<HTMLElement>("[data-launch-dot-state]")[7]!;
      expect(wideLegend.scrollWidth).toBeLessThanOrEqual(wideLegend.clientWidth + 1);
      expect(wideLastDot.getBoundingClientRect().right).toBeLessThanOrEqual(wideButton.getBoundingClientRect().right);
      expect(wideLegend.getBoundingClientRect().left).toBeGreaterThan(wideButton.getBoundingClientRect().left + 120);
    } finally {
      root.unmount();
      host.remove();
      __resetThemeStoreForTests();
    }
  });
}
