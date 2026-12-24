// @vitest-environment jsdom
// Owner bug 2026-12-04 (docs/parity/failed-marks.md): Lineage listed failed children first under a red count that never
// went away. GOAT 1 orders lineage by recency with no status rank (threadRelationships.ts:230-255); GOAT 2 keeps running
// work first and lets failed rows sink to the bottom, and the "N failed" counts name only failures not read yet.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { projectAgents } from "./project.ts";
import { emptyState, type HostState } from "../host/store.ts";
import { V1AgentsDetailsSection } from "./V1AgentsDetailsSection.tsx";

const held = vi.hoisted(() => ({ client: null as unknown }));
vi.mock("../host/HostProvider.tsx", async (original) => ({ ...(await original<object>()), useOptionalHostClient: () => held.client }));
vi.mock("./useAgents.ts", async (original) => ({ ...(await original<object>()), useAgents: () => ({ entries: [] }) }));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const fixture = thread_card__example as unknown as ThreadCard;
const at = (minutesAgo: number) => new Date(Date.UTC(2026, 11, 4, 9, 0, 0) - minutesAgo * 60_000).toISOString();

function makeCard(id: string, minutesAgo: number, overrides: Record<string, unknown> = {}): ThreadCard {
  return {
    ...fixture,
    id,
    title: id,
    kind: "user",
    botId: null,
    parent: null,
    status: "idle",
    needsYou: null,
    archivedAt: null,
    latestAnswerExcerpt: "",
    children: { total: 0, running: 0 },
    updatedAt: at(minutesAgo),
    ...overrides,
  } as ThreadCard;
}

const FAILED = { status: "failed", latestRunOutcome: "failed" };
const DONE = { latestRunOutcome: "completed", latestAnswerExcerpt: "ok" };
const FAILED_START = { status: "needs_you", needsYou: { kind: "resend", summary: "The engine could not start. Retry or drop?" }, latestRunOutcome: "failed", openResends: 1 };

function family(read: boolean): Record<string, ThreadCard> {
  const child = { parent: { threadId: "parent", byItemId: "item" } };
  const launched = { launchedBy: { threadId: "parent", kind: "launch", via: "thread_launch" } };
  const cards = [
    makeCard("parent", 0),
    // Previous agents: newest first would put the failures on top.
    makeCard("agent-failed-new", 1, { ...child, ...FAILED, unread: !read }),
    makeCard("agent-start-failed", 2, { ...child, ...FAILED_START, unread: !read }),
    makeCard("agent-done", 3, { ...child, ...DONE }),
    makeCard("agent-failed-seen", 4, { ...child, ...FAILED, unread: false }),
    makeCard("agent-done-old", 5, { ...child, ...DONE }),
    // Launched threads.
    makeCard("launch-failed-new", 1, { ...launched, ...FAILED, unread: !read }),
    makeCard("launch-running", 2, { ...launched, status: "running", activeRunId: "run-l" }),
    makeCard("launch-done", 3, { ...launched, ...DONE }),
    makeCard("launch-failed-seen", 4, { ...launched, ...FAILED, unread: false }),
  ];
  return Object.fromEntries(cards.map((card) => [card.id, card]));
}

let root: Root | null = null;
let container: HTMLDivElement | null = null;

function render(cards: Record<string, ThreadCard>) {
  container ??= document.body.appendChild(document.createElement("div"));
  root ??= createRoot(container);
  act(() => root!.render(createElement(V1AgentsDetailsSection, { threadId: "parent", card: cards.parent!, cards, onOpenThread: vi.fn() })));
  return container;
}

afterEach(() => {
  held.client = null;
  if (root) act(() => root!.unmount());
  root = null;
  container?.remove();
  container = null;
});

const names = (list: Element | null | undefined, attr: string) =>
  [...(list?.querySelectorAll("li") ?? [])].map((li) => li.querySelector("button")?.getAttribute("aria-label")?.replace(attr, ""));

describe("Launched threads the host holds back", () => {
  it("counts them in the total and reads the next page from Show more", () => {
    const nextChildren = vi.fn(async () => true);
    const pages = [{ projectId: null, parentThreadId: "parent", before: "c", totalCount: 34, remaining: 30, loading: false, failed: false, sort: "updated_at" }];
    held.client = { projectPages: { subscribe: () => () => {}, getLaunchSnapshot: () => pages, nextChildren } };
    const view = render(family(true));
    const toggle = view.querySelector<HTMLButtonElement>("[data-lineage-launched-toggle]")!;
    expect(toggle.textContent).toContain("34");
    // A held thread can be a failure that was read, so no done count is claimed.
    expect(toggle.getAttribute("aria-label")).not.toContain("done");
    act(() => toggle.click());
    const more = [...view.querySelectorAll<HTMLButtonElement>("[data-lineage-launched-group] button")].at(-1)!;
    act(() => more.click());
    expect(nextChildren).toHaveBeenCalledWith("parent", undefined);
  });
});

describe("Lineage failed rows (owner 2026-12-04)", () => {
  it("projects a child whose engine could not start as a failed agent on the live (client) path too", () => {
    const cards = family(false);
    const state: HostState = {
      ...emptyState(),
      cardsCaughtUp: true,
      cards,
      threads: {
        parent: { lines: [], streaming: {}, streamKinds: {}, running: {}, caughtUp: true, hasOlder: false, cursor: { epoch: "e1", seq: 1 }, replayRule: 0, checkpointFold: null, toolOutputs: {} } as never,
      },
    };
    const projection = projectAgents({ state, parentThreadId: "parent", recoveredNative: { epoch: "e1", entries: new Map(), complete: true, truncatedCount: 0 } });
    const startFailed = projection.entries.find((entry) => entry.childThreadId === "agent-start-failed");
    expect(startFailed?.lifecycle).toBe("failed");
    expect(startFailed?.needsYou).toBe(false);
  });

  it("lets failed agents and launched threads sink to the bottom and never shows a failed start as needing you", () => {
    const view = render(family(false));
    act(() => view.querySelector<HTMLButtonElement>("[data-lineage-previous-toggle]")!.click());
    expect(names(view.querySelector("[data-lineage-previous-agents]"), "Open previous agent: ")).toEqual([
      "agent-done",
      "agent-done-old",
      "agent-failed-new",
      "agent-start-failed",
      "agent-failed-seen",
    ]);
    const previous = view.querySelector("[data-lineage-previous-agents]")!;
    expect(previous.textContent).not.toMatch(/Needs you/);
    expect(view.querySelector("[data-lineage-previous-open]")!.textContent).not.toMatch(/need you/);

    act(() => view.querySelector<HTMLButtonElement>("[data-lineage-launched-toggle]")!.click());
    expect(names(view.querySelector("[data-lineage-launched-list]"), "Open launched thread: ")).toEqual([
      "launch-running",
      "launch-done",
      "launch-failed-new",
      "launch-failed-seen",
    ]);
  });

  it("counts only failures not read yet, so the headers go quiet once the person has read them", () => {
    const unread = render(family(false));
    // Unread: agent-failed-new and agent-start-failed; agent-failed-seen was already read.
    expect(unread.querySelector("[data-lineage-previous-open]")!.textContent).toContain("2 failed");
    const launchedToggle = unread.querySelector("[data-lineage-launched-toggle]")!;
    expect(launchedToggle.textContent).toContain("1 failed");
    expect(launchedToggle.getAttribute("aria-label")).toContain("1 failed");
    // The summary dot shows the most urgent state (running here) and names it on hover.
    expect(launchedToggle.querySelector('[data-lineage-status-dot="running"]')?.parentElement?.getAttribute("data-slot")).toBe("tooltip-trigger");

    const read = render(family(true));
    expect(read.querySelector("[data-lineage-previous-open]")!.textContent).not.toMatch(/failed/);
    const quietToggle = read.querySelector("[data-lineage-launched-toggle]")!;
    expect(quietToggle.textContent).not.toMatch(/failed/);
    expect(quietToggle.querySelector('[data-lineage-status-dot="failed"]')).toBeNull();
    expect(quietToggle.textContent).toContain("1 running");
  });

  it("marks running work in neutral ink, keeps finished rows clean and leaves red for failures (PHIL-02, PHIL-03)", () => {
    const view = render(family(false));
    const launchedToggle = view.querySelector("[data-lineage-launched-toggle]")!;
    const summaryDot = launchedToggle.querySelector<HTMLElement>('[data-lineage-status-dot="running"]')!;
    expect(summaryDot.className).toContain("bg-(--fg-muted)");
    expect(summaryDot.className).not.toMatch(/bg-info|bg-success/);
    const runningCount = [...launchedToggle.querySelectorAll<HTMLElement>("span")].find((span) => span.textContent === "1 running")!;
    expect(runningCount.className).toContain("text-muted-foreground");
    expect(runningCount.className).not.toContain("text-info");

    act(() => view.querySelector<HTMLButtonElement>("[data-lineage-launched-toggle]")!.click());
    act(() => view.querySelector<HTMLButtonElement>("[data-lineage-previous-toggle]")!.click());
    const rowOf = (ariaLabel: string) =>
      view.querySelector<HTMLButtonElement>('button[aria-label="' + ariaLabel + '"]')?.closest("li") ?? null;
    expect(view.querySelector('[data-lineage-status-dot="completed"]')).toBeNull();
    expect(view.querySelector(".bg-success")).toBeNull();
    const failed = [...view.querySelectorAll<HTMLElement>('[data-lineage-status-dot="failed"]')];
    expect(failed.length).toBeGreaterThan(0);
    for (const dot of failed) expect(dot.className).toContain("bg-destructive");
    for (const label of ["Open previous agent: agent-done", "Open launched thread: launch-done"]) {
      const row = rowOf(label);
      expect(row, label).not.toBeNull();
      expect(row!.querySelector("[data-lineage-status-dot]"), label).toBeNull();
    }
    expect(rowOf("Open launched thread: launch-running")!.querySelector('[data-lineage-status-dot="running"]')!.className).toContain("bg-(--fg-muted)");
  });
});
