// Real-Chromium browser verification for GOAT 2 Fleet node live sessions drill-down,
// 5 return-to-all paths, honest empty/offline UX states, and anchored hover tooltip coordinates.
import { useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import type { FleetSnapshot, HostSample, ThreadCard } from "@goat2/contracts-rs";
import { threadKey } from "../host/threadIdentity.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { V1Boundary } from "../surfaces.ts";
import { FleetScreen } from "./FleetScreen.tsx";

const SINCE = "2026-12-06T00:00:00.000Z";
const GiB = 1024 ** 3;

function makeSample(running: number, loadPerCore: number, memUsedGb: number, memTotalGb: number): HostSample {
  return {
    cpuPercent: Math.round(loadPerCore * 100),
    memoryUsedBytes: memUsedGb * GiB,
    memoryTotalBytes: memTotalGb * GiB,
    loadPerCore,
    disk: { level: "ok", since: SINCE, availableBytes: 240 * GiB, totalBytes: 1000 * GiB },
    maxThreads: null,
    heavySlots: 0,
    pressure: {
      level: loadPerCore >= 0.9 ? "critical" : "ok",
      since: SINCE,
      reasons: [],
      loadPerCore,
      eventLoopDelayMs: null,
    },
    admission: { running, waiting: 0, waitingThreadIds: [], maxRuns: null },
  };
}

function makeCard(overrides: Partial<ThreadCard> & { readonly id: string; readonly title: string }): ThreadCard {
  return {
    id: overrides.id,
    kind: "task",
    title: overrides.title,
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex-default" as ThreadCard["engine"]["providerInstanceId"],
      modelSelection: { provider: "codex", model: "gpt-5.4" } as unknown as ThreadCard["engine"]["modelSelection"],
      runtimeMode: "full-access" as ThreadCard["engine"]["runtimeMode"],
      cwd: "/Users/jun/Developer/goat2",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { total: 0, running: 0, needsYou: 0 },
    followUpMode: "queue" as ThreadCard["followUpMode"],
    archivedAt: null,
    updatedAt: "2026-12-07T06:50:00.000Z",
    epoch: 1 as unknown as ThreadCard["epoch"],
    appliedSeq: 1,
    cardSeq: 1,
    ...overrides as Partial<ThreadCard>,
  };
}

const cc08 = { nodeId: "cc-08", name: "cc-08" };

const snapshot: FleetSnapshot = {
  machines: [
    {
      status: { machine: { nodeId: "local-mac", name: "Studio Mac" }, state: "online", version: "1.0.0" },
      sample: makeSample(1, 0.32, 12, 32),
      work: { running: 1, attention: 0, agents: [] },
    },
    {
      status: { machine: { nodeId: "cc-08", name: "cc-08" }, state: "online", path: "relay", version: "1.0.0" },
      sample: makeSample(3, 1.0, 16, 24),
      work: { running: 2, attention: 1, agents: [] },
    },
    {
      status: { machine: { nodeId: "cc-13", name: "cc-13" }, state: "online", path: "direct", version: "1.0.0" },
      sample: { ...makeSample(0, 0.14, 6, 32), loadPerCore: null, cpuPercent: 0 },
      work: { running: 0, attention: 0, agents: [] },
    },
    {
      status: { machine: { nodeId: "travel-mbp", name: "travel-mbp" }, state: "offline", path: "relay", version: "1.0.0" },
    },
  ] as FleetSnapshot["machines"],
};

const cards: Record<string, ThreadCard> = {
  [threadKey("t-approval", cc08)]: makeCard({
    id: "t-approval",
    title: "Approve production schema migration",
    machine: cc08,
    status: "needs_you",
    needsYou: { kind: "approval" } as unknown as ThreadCard["needsYou"],
    needsYouAt: "2026-12-07T06:58:00.000Z",
    effectiveCwd: "/home/ubuntu/Developer/goat2",
  }),
  [threadKey("t-build", cc08)]: makeCard({
    id: "t-build",
    title: "Run cross-platform release checks",
    machine: cc08,
    status: "running",
    activeRunId: "run-cc08-1",
    activeRunStartedAt: "2026-12-07T06:53:00.000Z",
    effectiveCwd: "/home/ubuntu/Developer/goat2",
  }),
  "t-local": makeCard({
    id: "t-local",
    title: "Polish fleet map interaction",
    status: "running",
    activeRunId: "run-local-1",
    activeRunStartedAt: "2026-12-07T06:56:00.000Z",
    effectiveCwd: "/Users/jun/Developer/goat2",
  }),
};

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const fn of cleanups.splice(0).reverse()) fn();
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-theme");
  setWebLocaleForTest(null);
});

async function flushLayoutFrames() {
  if ("fonts" in document) {
    await document.fonts.ready;
  }
  await new Promise<void>((resolve) => {
    requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
  });
}

describe("FleetSessionsUX Chromium browser test", () => {
  it("drills into live sessions, anchors hover tooltip near the node, and supports all return-to-all paths in Light & Dark", async () => {
    await page.viewport(1280, 860);
    setWebLocaleForTest("en");

    const onOpenThread = vi.fn();
    const onOpenSettings = vi.fn();

    function Harness() {
      const [selected, setSelected] = useState<string | null>(null);
      return (
        <div
          data-test-fleet-root=""
          style={{
            backgroundColor: "var(--goat2-canvas, #FFFFFF)",
            height: "100vh",
            width: "100vw",
            display: "flex",
            padding: 24,
            boxSizing: "border-box",
            overflow: "hidden",
          }}
        >
          <V1Boundary style={{ display: "flex", flex: 1, minHeight: 0, minWidth: 0 }}>
            <FleetScreen
              snapshot={snapshot}
              unavailable={null}
              live={true}
              tab="table"
              onTab={vi.fn()}
              selectedMachineId={selected}
              onSelectMachine={setSelected}
              onOpenSettings={onOpenSettings}
              onOpenThread={onOpenThread}
              cards={cards}
              updateCheck={null}
            />
          </V1Boundary>
        </div>
      );
    }

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    root.render(<Harness />);
    cleanups.push(() => {
      root.unmount();
      host.remove();
    });

    await expect.poll(() => document.querySelector('[data-fleet-machine-node="cc-08"]')).not.toBeNull();
    await flushLayoutFrames();

    // 1. Hovering cc-08 positions the tooltip right beside the node (NOT stuck at top-left 0, 0).
    const cc08Node = document.querySelector<SVGGElement>('[data-fleet-machine-node="cc-08"]')!;
    const svg = document.querySelector<SVGSVGElement>('[data-fleet-graph-card] svg[role="group"]')!;
    await userEvent.hover(cc08Node);
    await expect.poll(() => document.querySelector('[data-fleet-node-tooltip="cc-08"]')).not.toBeNull();

    const nodeRect = cc08Node.getBoundingClientRect();
    const svgRect = svg.getBoundingClientRect();
    const tooltipRect = document.querySelector<HTMLElement>('[data-fleet-node-tooltip="cc-08"]')!.getBoundingClientRect();

    // Tooltip sits inside SVG card bounds and vertically aligned near the hovered node, far from top-left corner.
    expect(tooltipRect.left).toBeGreaterThanOrEqual(svgRect.left);
    expect(tooltipRect.right).toBeLessThanOrEqual(svgRect.right + 2);
    expect(Math.abs(tooltipRect.top + tooltipRect.height / 2 - (nodeRect.top + nodeRect.height / 2))).toBeLessThan(80);
    expect(
      Math.min(Math.abs(tooltipRect.left - nodeRect.right), Math.abs(nodeRect.left - tooltipRect.right)),
    ).toBeLessThan(60);

    // 2. Clicking cc-08 opens its Live Sessions panel and clicks through to onOpenThread.
    await userEvent.click(cc08Node);
    await expect.poll(() => document.querySelector('[data-fleet-machine-sessions="cc-08"]')).not.toBeNull();
    const firstRow = document.querySelector<HTMLButtonElement>('[data-fleet-session-state="attention"]')!;
    expect(firstRow.textContent).toContain("Approve production schema migration");
    await userEvent.click(firstRow);
    expect(onOpenThread).toHaveBeenCalledWith(threadKey("t-approval", cc08));

    // Check zero horizontal overflow in Light and OLED Dark while sessions panel is open.
    const rootEl = document.querySelector<HTMLElement>("[data-test-fleet-root]")!;
    expect(rootEl.scrollWidth).toBeLessThanOrEqual(rootEl.clientWidth + 1);
    document.documentElement.classList.add("dark");
    document.documentElement.setAttribute("data-theme", "dark");
    await flushLayoutFrames();
    expect(rootEl.scrollWidth).toBeLessThanOrEqual(rootEl.clientWidth + 1);

    // 3. Clicking the center GOAT hub resets selection back to All machines.
    const hub = document.querySelector<SVGGElement>("[data-fleet-hub]")!;
    await userEvent.click(hub);
    await expect.poll(() => document.querySelector("[data-fleet-machine-sessions]")).toBeNull();
    expect(document.querySelectorAll("[data-fleet-machine-row]").length).toBe(4);

    // 4. Selecting cc-13 shows empty state; pressing Escape clears it.
    await userEvent.click(document.querySelector<SVGGElement>('[data-fleet-machine-node="cc-13"]')!);
    await expect.poll(() => document.querySelector('[data-fleet-sessions-state="empty"]')).not.toBeNull();
    expect(document.querySelector('[data-fleet-machine-sessions="cc-13"]')?.textContent).toContain("CPU 0%");
    await userEvent.keyboard("{Escape}");
    await expect.poll(() => document.querySelector("[data-fleet-machine-sessions]")).toBeNull();

    // 5. Selecting travel-mbp shows offline state; clicking footer filter chip clears it.
    await userEvent.click(document.querySelector<SVGGElement>('[data-fleet-machine-node="travel-mbp"]')!);
    await expect.poll(() => document.querySelector('[data-fleet-sessions-state="offline"]')).not.toBeNull();
    await userEvent.click(document.querySelector<HTMLButtonElement>("[data-fleet-graph-filter-chip]")!);
    await expect.poll(() => document.querySelector("[data-fleet-machine-sessions]")).toBeNull();
  });
});
