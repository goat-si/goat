// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot, HostSample, ThreadCard } from "@goat2/contracts-rs";
import { threadKey } from "../host/threadIdentity.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { V1I18n } from "../i18n.tsx";
import { selectMachineSessions } from "./FleetMachineSessionsPanel.tsx";
import { FleetScreen } from "./FleetScreen.tsx";
import { installGraphJsdomShims, keyDownEvent } from "./fleetTestShims.ts";

const SINCE = "2026-12-06T00:00:00.000Z";

function makeSample(running: number, loadPerCore = 0.42, memUsedGb = 16, memTotalGb = 24): HostSample {
  const GiB = 1024 ** 3;
  return {
    cpuPercent: Math.round(loadPerCore * 100),
    memoryUsedBytes: memUsedGb * GiB,
    memoryTotalBytes: memTotalGb * GiB,
    loadPerCore,
    disk: { level: "ok", since: SINCE, availableBytes: 260 * GiB, totalBytes: 1000 * GiB },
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

const fleetSnapshot: FleetSnapshot = {
  machines: [
    {
      status: { machine: { nodeId: "local-mac", name: "Studio Mac" }, state: "online", version: "1.0.0" },
      sample: makeSample(1, 0.35, 10, 32),
      work: { running: 1, attention: 0, agents: [] },
    },
    {
      status: { machine: { nodeId: "cc-08", name: "cc-08" }, state: "online", path: "relay", version: "1.0.0" },
      sample: makeSample(3, 1.0, 16, 24),
      work: { running: 2, attention: 1, agents: [] },
    },
    {
      status: { machine: { nodeId: "cc-13", name: "cc-13" }, state: "online", path: "direct", version: "1.0.0" },
      sample: makeSample(0, 0.12, 6, 32),
      work: { running: 0, attention: 0, agents: [] },
    },
    {
      status: { machine: { nodeId: "travel-mbp", name: "travel-mbp" }, state: "offline", path: "relay", version: "1.0.0" },
    },
  ] as FleetSnapshot["machines"],
};

const cc08Ref = { nodeId: "cc-08", name: "cc-08" };

const liveCards: Record<string, ThreadCard> = {
  "local-1": makeCard({
    id: "local-1",
    title: "Local refactor pass",
    status: "running",
    activeRunId: "run-local-1",
    activeRunStartedAt: "2026-12-07T06:55:00.000Z",
    effectiveCwd: "/Users/jun/Developer/goat2",
  }),
  [threadKey("t-running-old", cc08Ref)]: makeCard({
    id: "t-running-old",
    title: "Compile release artifacts",
    machine: cc08Ref,
    status: "running",
    activeRunId: "run-1",
    activeRunStartedAt: "2026-12-07T06:40:00.000Z",
    effectiveCwd: "/home/ubuntu/workspace/goat2",
  }),
  [threadKey("t-needs-you", cc08Ref)]: makeCard({
    id: "t-needs-you",
    title: "Approve migration rollout",
    machine: cc08Ref,
    status: "needs_you",
    needsYou: { kind: "approval" } as unknown as ThreadCard["needsYou"],
    needsYouAt: "2026-12-07T06:58:00.000Z",
    effectiveCwd: "/home/ubuntu/workspace/infra",
  }),
  [threadKey("t-queued", cc08Ref)]: makeCard({
    id: "t-queued",
    title: "Queued benchmark sweep",
    machine: cc08Ref,
    status: "queued",
    lastActivityAt: "2026-12-07T06:59:00.000Z",
    effectiveCwd: "/home/ubuntu/workspace/bench",
  }),
  [threadKey("t-idle", cc08Ref)]: makeCard({
    id: "t-idle",
    title: "Finished historical thread",
    machine: cc08Ref,
    status: "idle",
  }),
  [threadKey("t-archived", cc08Ref)]: makeCard({
    id: "t-archived",
    title: "Archived running thread",
    machine: cc08Ref,
    status: "running",
    archivedAt: "2026-12-07T05:00:00.000Z",
  }),
};

let cleanupShims: (() => void) | null = null;
const unmounts: Array<() => void> = [];

afterEach(() => {
  while (unmounts.length > 0) unmounts.pop()?.();
  cleanupShims?.();
  cleanupShims = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function mountControlledFleet(options: {
  readonly initialSelected?: string | null;
  readonly cards?: Record<string, ThreadCard>;
  readonly onOpenThread?: (key: string) => void;
  readonly onOpenSettings?: (machineId: string) => void;
} = {}) {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  setWebLocaleForTest("en");
  const shims = installGraphJsdomShims();
  cleanupShims = shims.restore;

  const onOpenThread = options.onOpenThread ?? vi.fn();
  const onOpenSettings = options.onOpenSettings ?? vi.fn();
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);

  function Harness() {
    const [selected, setSelected] = useState<string | null>(options.initialSelected ?? null);
    return (
      <V1I18n>
        <FleetScreen
          snapshot={fleetSnapshot}
          unavailable={null}
          live={true}
          tab="table"
          onTab={vi.fn()}
          selectedMachineId={selected}
          onSelectMachine={setSelected}
          onOpenSettings={onOpenSettings}
          onOpenThread={onOpenThread}
          cards={options.cards ?? liveCards}
          updateCheck={null}
        />
      </V1I18n>
    );
  }

  act(() => {
    root.render(<Harness />);
  });
  act(() => shims.flushResize());

  unmounts.push(() => {
    act(() => root.unmount());
    container.remove();
  });

  return { container, onOpenThread, onOpenSettings };
}

function clickMachineNode(container: HTMLElement, machineId: string) {
  const node = container.querySelector<SVGGElement>(`[data-fleet-machine-node="${machineId}"]`);
  expect(node, `machine node ${machineId}`).not.toBeNull();
  act(() => {
    node?.dispatchEvent(new PointerEvent("pointerdown", { button: 0, clientX: 120, clientY: 120, bubbles: true }));
    node?.dispatchEvent(new PointerEvent("pointerup", { button: 0, clientX: 120, clientY: 120, bubbles: true }));
  });
}

describe("selectMachineSessions", () => {
  it("filters to one machine's non-archived active sessions sorted needs-you -> running -> queued", () => {
    const cc08Sessions = selectMachineSessions(liveCards, "cc-08", "local-mac");
    expect(cc08Sessions.map((item) => [item.card.id, item.state])).toEqual([
      ["t-needs-you", "attention"],
      ["t-running-old", "running"],
      ["t-queued", "queued"],
    ]);

    const localSessions = selectMachineSessions(liveCards, "local-mac", "local-mac");
    expect(localSessions.map((item) => item.card.id)).toEqual(["local-1"]);
  });
});

describe("Fleet machine node live sessions drill-down and return-to-all UX", () => {
  it("opens live sessions for the clicked machine, invokes onOpenThread, and scopes the Machines table", () => {
    const onOpenThread = vi.fn();
    const onOpenSettings = vi.fn();
    const { container } = mountControlledFleet({ onOpenThread, onOpenSettings });

    expect(container.querySelector("[data-fleet-machine-sessions]")).toBeNull();
    expect(container.querySelectorAll("[data-fleet-machine-row]").length).toBe(4);

    clickMachineNode(container, "cc-08");

    const panel = container.querySelector<HTMLElement>('[data-fleet-machine-sessions="cc-08"]');
    expect(panel).not.toBeNull();
    expect(panel?.textContent).toContain("cc-08");
    expect(panel?.textContent).toContain("Connected");
    expect(panel?.textContent).toContain("Load 100%");
    expect(panel?.textContent).toContain("Mem 67%");

    const rows = [...(panel?.querySelectorAll<HTMLButtonElement>("[data-fleet-session-row]") ?? [])];
    expect(rows.map((r) => r.dataset.fleetSessionState)).toEqual(["attention", "running", "queued"]);
    expect(rows[0]?.textContent).toContain("Approve migration rollout");
    expect(rows[1]?.textContent).toContain("Compile release artifacts");
    expect(rows[2]?.textContent).toContain("Queued benchmark sweep");

    // Clicking a session row opens that thread directly with its machine-scoped threadKey.
    act(() => {
      rows[0]?.click();
    });
    expect(onOpenThread).toHaveBeenCalledWith(threadKey("t-needs-you", cc08Ref));

    // Clicking Machine settings opens settings for cc-08.
    act(() => {
      panel?.querySelector<HTMLButtonElement>('[data-fleet-sessions-settings="cc-08"]')?.click();
    });
    expect(onOpenSettings).toHaveBeenCalledWith("cc-08");

    // Table scopes cleanly to 1 of 4 machines with a Show all cue.
    expect(container.querySelectorAll("[data-fleet-machine-row]").length).toBe(1);
    expect(container.querySelector('[data-fleet-table-scoped]')?.textContent).toContain("Showing 1 of 4 machines");
  });

  it("supports all 5 effortless return-to-all paths: center hub click, toggle re-click, SVG background click, Escape, and filter chips", () => {
    const { container } = mountControlledFleet();

    // 1. Center GOAT hub click clears selection
    clickMachineNode(container, "cc-08");
    expect(container.querySelector('[data-fleet-machine-sessions="cc-08"]')).not.toBeNull();
    const hub = container.querySelector<SVGGElement>("[data-fleet-hub]");
    expect(hub?.getAttribute("aria-label")).toBe("Show all machines");
    act(() => {
      hub?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    expect(container.querySelector("[data-fleet-machine-sessions]")).toBeNull();
    expect(container.querySelectorAll("[data-fleet-machine-row]").length).toBe(4);

    // 2. Toggle re-click on the selected machine node clears selection
    clickMachineNode(container, "cc-08");
    expect(container.querySelector('[data-fleet-machine-sessions="cc-08"]')).not.toBeNull();
    clickMachineNode(container, "cc-08");
    expect(container.querySelector("[data-fleet-machine-sessions]")).toBeNull();

    // 3. Background SVG canvas click clears selection
    clickMachineNode(container, "cc-08");
    expect(container.querySelector('[data-fleet-machine-sessions="cc-08"]')).not.toBeNull();
    const svg = container.querySelector<SVGSVGElement>('[data-fleet-graph-card] svg[role="group"]');
    act(() => {
      svg?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    expect(container.querySelector("[data-fleet-machine-sessions]")).toBeNull();

    // 4. Keyboard Escape clears selection
    clickMachineNode(container, "cc-08");
    expect(container.querySelector('[data-fleet-machine-sessions="cc-08"]')).not.toBeNull();
    act(() => {
      window.dispatchEvent(keyDownEvent("Escape"));
    });
    expect(container.querySelector("[data-fleet-machine-sessions]")).toBeNull();

    // 5a. Map footer interactive filter pill clears selection
    clickMachineNode(container, "cc-08");
    const footerChip = container.querySelector<HTMLButtonElement>("[data-fleet-graph-filter-chip]");
    expect(footerChip).not.toBeNull();
    expect(footerChip?.textContent).toContain("Filtered: cc-08");
    expect(footerChip?.textContent).toContain("Show all");
    act(() => {
      footerChip?.click();
    });
    expect(container.querySelector("[data-fleet-machine-sessions]")).toBeNull();

    // 5b. Sessions panel header "All machines" button clears selection
    clickMachineNode(container, "cc-08");
    act(() => {
      container.querySelector<HTMLButtonElement>("[data-fleet-sessions-clear]")?.click();
    });
    expect(container.querySelector("[data-fleet-machine-sessions]")).toBeNull();

    // 5c. Table scoped "Show all" link clears selection
    clickMachineNode(container, "cc-08");
    act(() => {
      container.querySelector<HTMLButtonElement>("[data-fleet-table-show-all]")?.click();
    });
    expect(container.querySelector("[data-fleet-machine-sessions]")).toBeNull();
  });

  it("renders honest empty, offline, and syncing states (UX-STATE-01)", () => {
    const { container } = mountControlledFleet();

    // Empty state on idle online machine (cc-13)
    clickMachineNode(container, "cc-13");
    const emptyState = container.querySelector('[data-fleet-sessions-state="empty"]');
    expect(emptyState).not.toBeNull();
    expect(emptyState?.textContent).toContain("No active sessions on cc-13");
    expect(emptyState?.querySelector("[data-fleet-sessions-show-all]")).not.toBeNull();

    // Offline state on travel-mbp
    clickMachineNode(container, "travel-mbp");
    const offlineState = container.querySelector('[data-fleet-sessions-state="offline"]');
    expect(offlineState).not.toBeNull();
    expect(offlineState?.textContent).toContain("travel-mbp is not connected");
    expect(container.querySelector('[data-fleet-sessions-settings="travel-mbp"]')).not.toBeNull();
    expect(offlineState?.querySelector("[data-fleet-sessions-show-all]")).not.toBeNull();

    // Syncing state when machine reports running > 0 but cards haven't arrived yet
    const { container: syncingContainer } = mountControlledFleet({ initialSelected: "cc-08", cards: {} });
    const syncingState = syncingContainer.querySelector('[data-fleet-sessions-state="syncing"]');
    expect(syncingState).not.toBeNull();
    expect(syncingState?.textContent).toContain("Syncing active sessions on cc-08");
  });

  it("renders an anchored HTML hover tooltip beside the hovered machine node (no native svg title)", () => {
    const { container } = mountControlledFleet();
    const node = container.querySelector<SVGGElement>('[data-fleet-machine-node="cc-08"]');
    expect(node).not.toBeNull();
    // Machine nodes no longer use native SVG <title> that pins at (0, 0) in Chromium/Electron.
    expect(node?.querySelector("title")).toBeNull();

    act(() => {
      node?.dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
    });
    const tooltip = container.querySelector<HTMLElement>('[data-fleet-node-tooltip="cc-08"]');
    expect(tooltip).not.toBeNull();
    expect(tooltip?.textContent).toContain("cc-08");
    expect(tooltip?.textContent).toContain("Connected");
    expect(Number.parseFloat(tooltip?.style.left ?? "0")).toBeGreaterThan(20);
    expect(Number.parseFloat(tooltip?.style.top ?? "0")).toBeGreaterThan(20);
  });
});
