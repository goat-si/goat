// @vitest-environment jsdom
// Wave 6A Bundle A (docs/design/devlog/2026-12-18-goat-design-philosophy-full-audit.md rows A1-A8): status marks in
// these surfaces speak in neutral ink (PHIL-03) and stay silent at their default (PHIL-02). Needs-you keeps its
// signal and real failures keep danger red.
import { readFileSync } from "node:fs";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { SidebarThreadSummary } from "../types";
import { ArtifactChip } from "./chat/TurnArtifactCards";
import { ComposerTasksBadge, type ComposerTaskStep } from "./chat/ComposerTasksBadge";
import { ThreadSearchPullRequestNumber, terminalStatusFromRunningIds } from "./ThreadStatusIndicators";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let container: HTMLDivElement | null = null;

function render(node: React.ReactNode): HTMLDivElement {
  container ??= document.body.appendChild(document.createElement("div"));
  root ??= createRoot(container);
  act(() => root!.render(node));
  return container;
}

afterEach(() => {
  if (root) act(() => root!.unmount());
  root = null;
  container?.remove();
  container = null;
});

const SURFACES = [
  "components/ThreadStatusIndicators.tsx",
  "agents/V1AgentsDetailsSection.tsx",
  "components/chat/ThreadAutomationsPanel.tsx",
  "components/chat/TurnArtifactCards.tsx",
  "components/chat/ComposerTasksBadge.tsx",
  "components/settings/ProviderModelsSection.tsx",
  "composer/ComposerTriggerMenu.tsx",
] as const;

describe("status hue silence (PHIL-02, PHIL-03)", () => {
  it("keeps raw palette hues and success green out of the audited status surfaces", () => {
    for (const file of SURFACES) {
      const source = readFileSync(new URL("../" + file, import.meta.url), "utf8");
      expect(source, file).not.toMatch(/\b(?:text|bg|fill)-(?:teal|violet|emerald|amber|zinc)-\d/);
      expect(source, file).not.toMatch(/\b(?:text|bg)-success\b/);
      expect(source, file).not.toMatch(/\btext-warning\b/);
      expect(source, file).not.toMatch(/h-\[3px\]/);
    }
  });

  it("draws a running terminal as a neutral glyph", () => {
    expect(terminalStatusFromRunningIds([])).toBeNull();
    expect(terminalStatusFromRunningIds(["term-1"])).toEqual({
      label: "Terminal process running",
      colorClass: "text-muted-foreground",
      pulse: true,
    });
  });

  it("hovers a settled search row's PR number to primary ink for every state", () => {
    const thread = (state: string, number: number, isDraft: boolean) =>
      ({
        id: "pr-" + number,
        environmentId: "local",
        linkedPullRequest: null,
        branchPullRequest: null,
        pullRequests: [
          {
            host: "github.com",
            repository: "org/repo",
            number,
            url: "https://github.com/org/repo/pull/" + number,
            source: "agent",
            linkedAt: "2026-12-01T10:00:00.000Z",
            stack: null,
            snapshot: { state, title: "PR", headBranch: "feat/x", baseBranch: "main", isDraft, updatedAt: null, syncedAt: "2026-12-01T10:00:00.000Z" },
          },
        ],
      }) as unknown as SidebarThreadSummary;
    const cases = [["open", 11, true], ["open", 12, false], ["merged", 13, false], ["closed", 14, false]] as const;
    for (const [state, number, isDraft] of cases) {
      const view = render(
        createElement(ThreadSearchPullRequestNumber, { thread: thread(state, number, isDraft), query: String(number), enabled: false, settled: true }),
      );
      const badge = view.querySelector<HTMLElement>("span[aria-label]");
      expect(badge, state + " " + number).not.toBeNull();
      expect(badge!.className).toContain("group-hover/sidebar-row:text-foreground");
      expect(badge!.className).not.toMatch(/violet|success|destructive|zinc/);
    }
  });

  it("names an artifact card's change in muted text without a colored dot", () => {
    for (const change of ["created", "updated", "saved"] as const) {
      const view = render(
        createElement(ArtifactChip, { artifactId: "a-" + change, version: 1, title: "Plan", kind: "markdown", change, machine: null, panelThreadId: null }),
      );
      const status = view.querySelector<HTMLElement>("[data-artifact-chip-status]")!;
      expect(status.textContent).toBe({ created: "Created", updated: "Updated", saved: "Saved" }[change]);
      expect(status.querySelector(".rounded-full")).toBeNull();
      expect(status.className).toContain("text-muted-foreground");
    }
  });

  it("fills one recessed task track in ink and leaves the finished count uncolored", () => {
    const steps: ComposerTaskStep[] = [
      { step: "Read", status: "completed" },
      { step: "Patch", status: "completed" },
      { step: "Test", status: "inProgress" },
      { step: "Ship", status: "pending" },
    ];
    const view = render(
      createElement(ComposerTasksBadge, { expanded: false, onToggle: () => {}, placement: "inline", progress: { step: "Test", completedSteps: 2, totalSteps: 4, live: true }, steps }),
    );
    const track = view.querySelector<HTMLElement>("[data-composer-task-track]")!;
    expect(track.className).toMatch(/rounded-full/);
    expect(track.className).toContain("bg-(--surface-bevel-outer)");
    const segments = [...track.querySelectorAll<HTMLElement>("[data-composer-task-segment]")];
    expect(segments.map((segment) => segment.dataset.composerTaskSegment)).toEqual(["completed", "completed", "inProgress", "pending"]);
    expect(segments[0]!.className).toContain("bg-(--fg-primary)");
    expect(segments[2]!.className).toContain("bg-(--fg-faint)");
    expect(segments[3]!.className).not.toMatch(/\bbg-/);

    render(
      createElement(ComposerTasksBadge, { expanded: false, onToggle: () => {}, placement: "inline", progress: { step: "Ship", completedSteps: 4, totalSteps: 4, live: false }, steps }),
    );
    const count = view.querySelector<HTMLElement>('[data-composer-task-progress="true"]')!;
    expect(count.textContent).toBe("4/4");
    expect(count.className).not.toMatch(/success/);
  });
});

