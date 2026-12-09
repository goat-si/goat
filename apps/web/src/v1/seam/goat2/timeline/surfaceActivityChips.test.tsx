// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { ScreenRunMeta } from "@goat2/contracts-rs";
import { ScreenRunInlineSummary, ScreenRunRowIcon } from "../../components/chat/ScreenRunInline.tsx";
import { ScreenRunMetaStrip } from "../../components/chat/ScreenRunMetaStrip.tsx";
import { deriveSurfaceActivity, primarySurfaceIconTarget } from "./surfaceActivityChips.ts";
import { ToolRowDecorationsContext, type ToolRowDecoration } from "./toolRowDecorations.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
});

function renderInlineRow(meta: ScreenRunMeta, outcome?: string): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      createElement(
        "div",
        { "data-test-row": "" },
        createElement(ScreenRunRowIcon, { screenRun: meta }),
        createElement(ScreenRunInlineSummary, { screenRun: meta, outcome }),
      ),
    );
  });
  cleanups.push(() => {
    act(() => {
      root.unmount();
    });
  });
  return container;
}

function renderStrip(meta: ScreenRunMeta, expanded = false): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const map = new Map<string, ToolRowDecoration>([["item-1", { screenRun: meta }]]);
  act(() => {
    root.render(
      createElement(
        ToolRowDecorationsContext,
        { value: map },
        createElement(ScreenRunMetaStrip, { itemId: "item-1", expanded }),
      ),
    );
  });
  cleanups.push(() => {
    act(() => {
      root.unmount();
    });
  });
  return container;
}

describe("surfaceActivityChips, ScreenRunInline, and expanded-only ScreenRunMetaStrip", () => {
  it("renders a single-line live Browser row with bespoke leading icon, site target, and navigating verb", () => {
    const meta: ScreenRunMeta = {
      status: "running",
      durationMs: 420,
      targets: [{ kind: "tab", label: "github.com", tabId: "tab-1" }],
      calls: [
        {
          method: "navigate_tab",
          verb: "open",
          outcome: "confirmed",
          durationMs: 120,
        },
      ],
    };

    const activity = deriveSurfaceActivity(meta);
    expect(activity).not.toBeNull();
    expect(activity?.chips).toHaveLength(1);
    expect(activity?.chips[0]).toMatchObject({
      surface: "browser",
      targetKind: "tab",
      targetLabel: "github.com",
      actionKey: "navigating",
      running: true,
    });

    const container = renderInlineRow(meta, "confirmed");
    expect(container.querySelectorAll("svg")).toHaveLength(1);
    expect(container.querySelector('[data-surface-icon="browser"]')).not.toBeNull();
    expect(container.querySelector('[data-screen-target-kind="tab"]')?.textContent).toBe("github.com");
    expect(container.querySelector('[data-screen-activity-action="navigating"]')?.textContent).toBe("Navigating");
    expect(container.querySelector("[data-screen-activity-live-dot]")).not.toBeNull();
    // Sub-second running duration is hidden to avoid 0s noise, and normal "confirmed" outcome is omitted.
    expect(container.querySelector("[data-screen-run-duration]")).toBeNull();
    expect(container.querySelector("[data-screen-outcome]")).toBeNull();
    // Collapsed strip renders nothing (zero indented second line).
    expect(renderStrip(meta, false).innerHTML).toBe("");
  });

  it("renders a single-line completed Computer row with bespoke icon, bundleId, single duration, and expanded calls", () => {
    const meta: ScreenRunMeta = {
      status: "completed",
      durationMs: 1450,
      actionCount: 3,
      targets: [{ kind: "app", label: "Notes", bundleId: "com.apple.Notes" }],
      calls: [
        {
          method: "click",
          verb: "click",
          outcome: "confirmed",
          durationMs: 40,
        },
      ],
    };

    const row = renderInlineRow(meta, "confirmed");
    expect(row.querySelector('[data-surface-icon="computer"]')).not.toBeNull();
    const target = row.querySelector('[data-screen-target-kind="app"]');
    expect(target?.getAttribute("data-screen-target-bundle-id")).toBe("com.apple.Notes");
    expect(target?.textContent).toBe("Notes");
    expect(row.querySelector('[data-screen-activity-action="clicking"]')?.textContent).toBe("Clicked");
    expect(row.querySelector("[data-screen-activity-live-dot]")).toBeNull();
    expect(row.querySelector("[data-screen-run-action-count]")?.textContent).toBe("3 actions");
    expect(row.querySelector("[data-screen-run-duration]")?.textContent).toBe("1.4s");
    expect(row.textContent).not.toContain("confirmed");

    // Collapsed strip is empty; expanded strip reveals per-call receipts.
    expect(renderStrip(meta, false).innerHTML).toBe("");
    const expandedStrip = renderStrip(meta, true);
    expect(expandedStrip.querySelector("[data-screen-run-calls]")?.textContent).toContain("click · confirmed · 40ms");
  });

  it("renders a single-line live Phone row with mobile-native tapping verb and bespoke phone SVG", () => {
    const meta: ScreenRunMeta = {
      status: "running",
      durationMs: 2100,
      actionCount: 2,
      targets: [{ kind: "phone", label: "GOAT Dev iPhone · Settings", bundleId: "com.apple.Preferences" }],
      steps: ["phoneBind", "phoneObserve", "phoneTap"],
    };

    const row = renderInlineRow(meta);
    expect(row.querySelector('[data-surface-icon="phone"]')).not.toBeNull();
    const target = row.querySelector('[data-screen-target-kind="phone"]');
    expect(target?.getAttribute("data-screen-surface")).toBe("phone");
    expect(target?.textContent).toBe("GOAT Dev iPhone · Settings");
    expect(row.querySelector('[data-screen-activity-action="tapping"]')?.textContent).toBe("Tapping");
    expect(row.querySelector("[data-screen-activity-live-dot]")).not.toBeNull();
    expect(row.querySelector("[data-screen-run-duration]")?.textContent).toBe("2.1s");
  });

  it("caps inline targets at 2 with +N overflow and surfaces non-confirmed errors inline", () => {
    const meta: ScreenRunMeta = {
      status: "failed",
      errorCode: "target_closed",
      targets: [
        { kind: "tab", label: "github.com" },
        { kind: "app", label: "Notes" },
        { kind: "phone", label: "GOAT Dev iPhone" },
      ],
      steps: ["phoneSwipe"],
    };

    const row = renderInlineRow(meta, "failed");
    expect(row.querySelectorAll("[data-screen-target-kind]")).toHaveLength(2);
    expect(row.querySelector("[data-screen-target-overflow]")?.textContent).toBe("+1");
    expect(row.querySelector("[data-screen-run-error]")?.textContent).toBe("target_closed");
  });

  it("derives primarySurfaceIconTarget with iconHash and bundleId, falling back to bespoke SVG without a host", () => {
    const hash = "a".repeat(64);
    const meta: ScreenRunMeta = {
      status: "completed",
      targets: [
        { kind: "tab", label: "github.com", iconHash: hash },
        { kind: "app", label: "Notes", bundleId: "com.apple.Notes", iconHash: "b".repeat(64) },
      ],
    };
    expect(primarySurfaceIconTarget(meta)).toEqual({
      surface: "computer",
      iconHash: "b".repeat(64),
      bundleId: "com.apple.Notes",
      appName: "Notes",
    });
    // Without a connected host client, ScreenRunRowIcon renders the bespoke fallback immediately.
    const row = renderInlineRow(meta);
    expect(row.querySelector('[data-surface-icon="computer"]')).not.toBeNull();
    expect(row.querySelector("[data-surface-real-icon]")).toBeNull();
  });
});
