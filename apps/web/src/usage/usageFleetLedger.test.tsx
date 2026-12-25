// @vitest-environment jsdom
// Tokens & cost across machines (query_usage machine / fleet), 1D by hour with a Line / Bar toggle, and the 30D / All
// contribution calendar.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { UsageLedgerAggregate, UsageLedgerBucket, UsageLedgerScopeReport, UsageLedgerSnapshot } from "@goat2/contracts-rs";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { V1I18n } from "../i18n.tsx";
import { readUsagePagePreferences } from "../components/usage/usagePagePreferences.ts";
import type { FleetMachineSummary } from "./fleetAccountQuota.ts";
import { UsageScopeContext, type UsageScopeContextValue } from "./usageScopeContext.tsx";
import type { ScopedUsageLedgerState } from "./useScopedUsageLedger.ts";
import type { DailyTotals } from "@goat2/usage-model";
import { stackedCurvePeak, stackedSmoothLinePaths, UsageDailyChart } from "./UsageDailyChart.tsx";
import { V1UsageScreen } from "./V1UsageScreen.tsx";
import { resetUsageLimitsRefreshForTests } from "./limitsRefresh.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-12-10T12:00:00.000Z");

function agg(totalTokens: number, costUsd: number): UsageLedgerAggregate {
  return {
    eventCount: 1,
    inputTokens: totalTokens,
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    outputTokens: 0,
    reasoningTokens: 0,
    totalTokens,
    cacheHitRate: 0,
    estimatedCostUsd: costUsd,
    effectiveCostUsd: costUsd,
    pricedEventCount: 1,
    unpricedEventCount: 0,
  };
}

function bucket(window: UsageLedgerBucket["window"], tokens: number, extra: Partial<UsageLedgerBucket> = {}): UsageLedgerBucket {
  const totals = agg(tokens, tokens / 100_000);
  return {
    window,
    totals,
    byProvider: [{ provider: "codex", aggregate: totals }],
    byModel: [{ provider: "codex", model: "gpt-6.1-sol", aggregate: totals }],
    byDay: [{ day: "2026-12-10", provider: "codex", sessionCount: 2, aggregate: totals }],
    bySession: [{ provider: "codex", sessionId: "s-" + window, models: ["gpt-6.1-sol"], aggregate: totals }],
    ...extra,
  };
}

/** A ledger whose every number is a multiple of tokens, so a page shows which machine it reads. */
function ledger(tokens: number, generatedAt = "2026-12-10T11:59:00.000Z"): UsageLedgerSnapshot {
  const days = [
    { day: "2026-11-20", provider: "codex" as const, sessionCount: 1, aggregate: agg(tokens / 10, 0.1) },
    { day: "2026-12-01", provider: "codex" as const, sessionCount: 3, aggregate: agg(tokens / 2, 1) },
    { day: "2026-12-10", provider: "codex" as const, sessionCount: 2, aggregate: agg(tokens, 2) },
  ];
  return {
    generatedAt,
    today: bucket("today", tokens, {
      byHour: [
        { hour: "2026-12-10T03", provider: "codex", sessionCount: 1, aggregate: agg(tokens / 4, 0.5) },
        { hour: "2026-12-10T09", provider: "codex", sessionCount: 2, aggregate: agg((tokens * 3) / 4, 1.5) },
      ],
    }),
    week7d: bucket("week7d", tokens * 2),
    month30d: bucket("month30d", tokens * 3, { byDay: days }),
    quarter90d: bucket("quarter90d", tokens * 4, { byDay: days }),
    all: bucket("all", tokens * 5, { byDay: [{ day: "2025-06-01", provider: "codex", sessionCount: 4, aggregate: agg(tokens, 3) }, ...days] }),
  };
}

function machine(nodeId: string, name: string, isLocal: boolean): FleetMachineSummary {
  return { nodeId, name, isLocal, state: "online", online: true, lastSeenAt: null, feedStatus: "live", refusal: null, signedInAccountCount: 1, reportingProviderCount: 1 };
}

function scope(over: Partial<UsageScopeContextValue>): UsageScopeContextValue {
  return {
    hasSidebar: true,
    tab: "tokens",
    onTabChange: () => {},
    selectedProvider: null,
    onSelectProvider: () => {},
    selectedMachineId: null,
    onSelectMachine: () => {},
    fleetView: null,
    selectedMachine: null,
    selectedMachineEntries: null,
    selectedMachineRefused: null,
    selectedMachineIsRemote: false,
    ...over,
  };
}

function scoped(state: Partial<ScopedUsageLedgerState>): ScopedUsageLedgerState {
  return { status: "ready", ledger: null, refresh: async () => {}, ...state };
}

let unmount: (() => void) | null = null;
let disposeSettings: Disposable | null = null;

beforeEach(() => {
  window.localStorage.clear();
  resetUsageLimitsRefreshForTests();
  disposeSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, timestampFormat: "24-hour" });
});

afterEach(() => {
  unmount?.();
  unmount = null;
  disposeSettings?.[Symbol.dispose]();
  disposeSettings = null;
});

function mount(local: UsageLedgerSnapshot | null, value: UsageScopeContextValue | null) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  unmount = () => {
    act(() => root.unmount());
    host.remove();
  };
  const screen = (
    <V1UsageScreen
      entries={[]}
      providersRefused={null}
      cards={{}}
      usageLedger={local}
      onRefreshProviders={async () => {}}
      onOpenThread={() => {}}
      now={NOW}
    />
  );
  act(() => {
    root.render(<V1I18n>{value ? <UsageScopeContext.Provider value={value}>{screen}</UsageScopeContext.Provider> : screen}</V1I18n>);
  });
  return host;
}

async function clickToggle(host: HTMLElement, selector: string, label: string) {
  const button = [...host.querySelectorAll<HTMLButtonElement>(selector + ' [data-slot="toggle"]')].find((b) => b.textContent?.trim() === label);
  expect(button, label).toBeTruthy();
  await act(async () => {
    button?.click();
  });
}

describe("Tokens & cost of another machine", () => {
  const studio = machine("studio", "mac-studio", false);
  const report = (status: "reporting" | "unreachable" | "unsupported"): UsageLedgerScopeReport => ({
    machines: [{ machine: { nodeId: "studio", name: "mac-studio" }, status, ...(status === "reporting" ? { totals: { today: agg(1, 0), week7d: agg(1, 0), month30d: agg(1, 0), all: agg(1, 0) } } : { detail: "timed out" }) }],
    omittedMachines: 0,
  });

  it("shows that machine's own ledger, never this host's", () => {
    const host = mount(
      ledger(1_000_000),
      scope({ selectedMachineId: "studio", selectedMachine: studio, selectedMachineIsRemote: true, scopedLedger: scoped({ ledger: { snapshot: ledger(7_000_000), scope: report("reporting") } }) }),
    );
    // 7d of the remote ledger: 14M tokens; this host's 2M never shows.
    expect(host.querySelector("[data-usage-remote-tokens-notice]")).toBeNull();
    expect(host.textContent).toContain("14M");
    expect(host.textContent).not.toContain("2M tokens");
  });

  it("says why when the machine did not answer or runs an older GOAT, and offers a retry", () => {
    let retried = 0;
    const host = mount(
      ledger(1_000_000),
      scope({
        selectedMachineId: "studio",
        selectedMachine: studio,
        selectedMachineIsRemote: true,
        scopedLedger: scoped({ ledger: { snapshot: ledger(0), scope: report("unreachable") }, refresh: async () => { retried += 1; } }),
      }),
    );
    const notice = host.querySelector<HTMLElement>('[data-usage-remote-tokens-notice="studio"]');
    expect(notice?.dataset.usageRemoteLedgerStatus).toBe("unreachable");
    expect(notice?.textContent).toContain("mac-studio did not answer");
    const retry = [...(notice?.querySelectorAll("button") ?? [])].find((b) => b.textContent === "Try again");
    act(() => retry?.click());
    expect(retried).toBe(1);
    expect(host.querySelector("[data-usage-daily-chart]")).toBeNull();
  });

  it("keeps the update notice on a host that cannot read other machines", () => {
    const host = mount(
      ledger(1_000_000),
      scope({ selectedMachineId: "studio", selectedMachine: studio, selectedMachineIsRemote: true, scopedLedger: scoped({ status: "unsupported" }) }),
    );
    expect(host.querySelector('[data-usage-remote-tokens-notice="studio"]')?.textContent).toContain("cannot read other machines");
  });
});

describe("Tokens & cost for All machines", () => {
  it("shows the merged ledger and each machine's share, and opens a machine from its row", () => {
    const opened: Array<string | null> = [];
    const report: UsageLedgerScopeReport = {
      machines: [
        { machine: { nodeId: "here", name: "lidge" }, status: "reporting", totals: { today: agg(1, 0), week7d: agg(2_000_000, 20), month30d: agg(1, 0), all: agg(1, 0) } },
        { machine: { nodeId: "studio", name: "mac-studio" }, status: "reporting", totals: { today: agg(1, 0), week7d: agg(6_000_000, 60), month30d: agg(1, 0), all: agg(1, 0) } },
        { machine: { nodeId: "old", name: "old-laptop" }, status: "unsupported", detail: "remote host does not advertise usage capability" },
      ],
      omittedMachines: 2,
    };
    const host = mount(ledger(1_000_000), scope({ onSelectMachine: (id) => opened.push(id), scopedLedger: scoped({ ledger: { snapshot: ledger(4_000_000), scope: report } }) }));
    expect(host.textContent).toContain("8M");
    // The note stands with the numbers it qualifies, above the total, not only in the list at the end.
    const note = host.querySelector<HTMLElement>('[data-usage-fleet-ledger-status="partial"]')!;
    expect(note.textContent).toBe("These totals cover 2 of 5 machines. The rest could not be read.");
    expect(note.compareDocumentPosition(host.querySelector("[data-usage-range-selector]")!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const rows = [...host.querySelectorAll<HTMLElement>("[data-usage-fleet-machine]")];
    expect(rows.map((row) => row.dataset.usageFleetMachine)).toEqual(["here", "studio", "old"]);
    expect(rows[1]?.textContent).toContain("6M");
    expect(rows[2]?.dataset.status).toBe("unsupported");
    expect(rows[2]?.textContent).toContain("Older GOAT");
    expect(host.querySelector("[data-usage-fleet-machines]")?.textContent).toContain("2 more machines were not read");
    // By machine is the last section, so a long fleet never pushes Daily tokens below the fold: the chart follows the
    // overview directly, and totals, By model and Top sessions all come before the machines.
    const view = host.querySelector('[data-usage-tab-panel="tokens"] > div:last-child');
    const sections = [...(view?.children ?? [])].filter((child) => child.tagName === "SECTION");
    expect(sections.map((section) => section.getAttribute("aria-label") ?? "")).toEqual([
      "Usage overview",
      "Daily usage chart",
      "Token and cost totals",
      "Usage by model",
      "Top sessions",
      "Token and cost use by machine",
    ]);
    expect(sections.at(-1)?.hasAttribute("data-usage-fleet-machines")).toBe(true);
    act(() => rows[1]?.querySelector("button")?.click());
    expect(opened).toEqual(["studio"]);
  });

  it("keeps this host's ledger while other machines are read, and says so", () => {
    const host = mount(ledger(1_000_000), scope({ scopedLedger: scoped({ status: "loading" }) }));
    expect(host.textContent).toContain("2M");
    const status = host.querySelector('[data-usage-fleet-ledger-status="loading"]');
    expect(status?.textContent).toContain("Reading other machines");
    // The status qualifies the numbers below it, so it stays above them while the machine list moves to the bottom.
    const overview = host.querySelector('section[aria-label="Usage overview"]');
    expect(overview).not.toBeNull();
    expect(status!.compareDocumentPosition(overview!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(host.querySelector("[data-usage-fleet-machines]")).toBeNull();
  });

  it.each(["loading", "unsupported", "failed"] as const)(
    "says the fleet is %s even when this host's ledger is empty, so an empty page never reads as fleet-wide",
    (status) => {
      const host = mount(ledger(0), scope({ scopedLedger: scoped({ status }) }));
      const note = host.querySelector(`[data-usage-fleet-ledger-status="${status}"]`);
      expect(note).not.toBeNull();
      expect(note?.textContent?.trim().length).toBeGreaterThan(0);
      expect(host.textContent).toContain("No CLI");
      expect(host.querySelector('section[aria-label="Usage overview"]')).toBeNull();
      expect(host.querySelector("[data-usage-fleet-machines]")).toBeNull();
    },
  );
});

describe("Tokens & cost charts", () => {
  it("draws Today by hour and switches between bars and lines, remembering the choice", async () => {
    const host = mount(ledger(1_000_000), scope({}));
    await clickToggle(host, "[data-usage-range-selector]", "Today");
    const chart = host.querySelector<HTMLElement>("[data-usage-daily-chart]");
    expect(chart?.textContent).toContain("Tokens by hour");
    expect(chart?.querySelectorAll("[data-usage-chart-column]")).toHaveLength(24);
    expect(chart?.querySelector('[data-usage-chart-bar="09"]')).not.toBeNull();
    expect(host.querySelector('[data-usage-chart-kind="bar"]')).not.toBeNull();

    await clickToggle(host, "[data-usage-chart-view-selector]", "Line");
    expect(host.querySelector('[data-usage-chart-kind="line"]')).not.toBeNull();
    const line = host.querySelector<SVGPathElement>('[data-usage-chart-line="codex"]');
    // A smoothed curve that stops at the latest hour with use (09:00): the hours ahead are not drawn as zero.
    expect(line?.getAttribute("d")?.startsWith("M0.5,")).toBe(true);
    expect(line?.getAttribute("d")?.match(/ C/g)).toHaveLength(9);
    expect(host.querySelector("[data-usage-chart-bar]")).toBeNull();
    expect(readUsagePagePreferences().chartKind).toBe("line");

    // The 7-day chart keeps the choice.
    await clickToggle(host, "[data-usage-range-selector]", "7d");
    expect(host.querySelector('[data-usage-chart-kind="line"]')).not.toBeNull();
    await clickToggle(host, "[data-usage-chart-view-selector]", "Bar");
    expect(host.querySelector('[data-usage-chart-kind="bar"]')).not.toBeNull();
    expect(readUsagePagePreferences().chartKind).toBe("bar");
  });

  it("opens 30D and All on the contribution calendar with grades, a legend and a day tooltip", async () => {
    const host = mount(ledger(1_000_000), scope({}));
    await clickToggle(host, "[data-usage-range-selector]", "30d");
    const heatmap = host.querySelector<HTMLElement>("[data-usage-heatmap]");
    expect(heatmap).not.toBeNull();
    expect(host.querySelector('[data-usage-chart-view="heatmap"]')?.textContent).toContain("Token activity");
    const cells = heatmap?.querySelectorAll<HTMLButtonElement>("[data-usage-heatmap-cell]") ?? [];
    expect(cells).toHaveLength(30);
    const peak = heatmap?.querySelector<HTMLButtonElement>('[data-usage-heatmap-cell="2026-12-10"]');
    expect(peak?.dataset.grade).toBe("4");
    expect(heatmap?.querySelector('[data-usage-heatmap-cell="2026-11-20"]')?.getAttribute("data-grade")).toBe("2");
    expect(heatmap?.querySelector('[data-usage-heatmap-cell="2026-12-05"]')?.getAttribute("data-grade")).toBe("0");
    expect(heatmap?.querySelectorAll("[data-usage-heatmap-legend] [data-grade]")).toHaveLength(5);
    expect([...(heatmap?.querySelectorAll("[data-usage-heatmap-weekday]") ?? [])].map((n) => n.textContent)).toEqual(["Mon", "Wed", "Fri"]);
    // Only the latest day is in the tab order; focus shows its tooltip, arrows move by day and week.
    expect([...cells].filter((cell) => cell.tabIndex === 0).map((cell) => cell.dataset.usageHeatmapCell)).toEqual(["2026-12-10"]);
    act(() => peak?.focus());
    const tip = heatmap?.querySelector<HTMLElement>('[data-usage-heatmap-tooltip="2026-12-10"]');
    expect(tip?.textContent).toContain("1M tokens");
    expect(tip?.textContent).toContain("$2.00");
    expect(tip?.textContent).toContain("2 sessions");
    act(() => peak?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true })));
    expect(document.activeElement?.getAttribute("data-usage-heatmap-cell")).toBe("2026-12-03");

    await clickToggle(host, "[data-usage-range-selector]", "All");
    const all = host.querySelector<HTMLElement>("[data-usage-heatmap]");
    expect(all?.querySelector('[data-usage-heatmap-cell="2025-06-01"]')?.getAttribute("data-grade")).not.toBe("0");
    expect(all?.querySelectorAll("[data-usage-heatmap-month]").length).toBeGreaterThan(6);

    // Picking Line leaves the calendar for the chart on long ranges, and that is remembered too.
    await clickToggle(host, "[data-usage-chart-view-selector]", "Line");
    expect(host.querySelector("[data-usage-heatmap]")).toBeNull();
    expect(host.querySelector('[data-usage-chart-kind="line"]')).not.toBeNull();
    expect(readUsagePagePreferences().longRangeView).toBe("chart");
    await clickToggle(host, "[data-usage-chart-view-selector]", "Heatmap");
    expect(host.querySelector("[data-usage-heatmap]")).not.toBeNull();
    expect(readUsagePagePreferences().longRangeView).toBe("heatmap");
  });
});

describe("stackedSmoothLinePaths with one layer", () => {
  it("curves through every reading without overshooting, so a line never dips below zero", () => {
    const points = [[0.5, 100], [1.5, 100], [2.5, 10], [3.5, 95], [4.5, 100]] as const;
    const d = stackedSmoothLinePaths(points.map(([x]) => x), [points.map(([, y]) => 100 - y)])[0] ?? "";
    expect(d.startsWith("M0.5,100")).toBe(true);
    const segments = d.split(" C").slice(1).map((segment) => segment.trim().split(" ").map((pair) => pair.split(",").map(Number)));
    expect(segments).toHaveLength(4);
    segments.forEach((segment, index) => {
      const from = points[index]?.[1] ?? 0;
      const to = points[index + 1]?.[1] ?? 0;
      // Each segment ends on its reading, and both control points stay between its two readings.
      expect(segment[2]).toEqual([points[index + 1]?.[0], to]);
      for (const control of segment.slice(0, 2)) {
        expect(control[1] ?? Number.NaN).toBeGreaterThanOrEqual(Math.min(from, to) - 1e-9);
        expect(control[1] ?? Number.NaN).toBeLessThanOrEqual(Math.max(from, to) + 1e-9);
      }
    });
    // Two equal readings stay a flat line (zero use is drawn on the baseline).
    expect(segments[0]?.every(([, y]) => y === 100)).toBe(true);
    expect(stackedSmoothLinePaths([0.5], [[60]])).toEqual(["M0.5,40"]);
    expect(stackedSmoothLinePaths([], [[]])).toEqual([""]);
  });
});

describe("stackedSmoothLinePaths", () => {
  type Segment = number[][];
  const parse = (d: string): Segment[] =>
    d.split(" C").slice(1).map((segment) => segment.trim().split(" ").map((pair) => pair.split(",").map(Number)));
  const start = (d: string) => (d.slice(1).split(" ")[0] ?? "").split(",").map(Number);
  const bezierY = (y0: number, segment: Segment, t: number) => {
    const [c1, c2, end] = segment;
    const u = 1 - t;
    return u * u * u * y0 + 3 * u * u * t * (c1?.[1] ?? 0) + 3 * u * t * t * (c2?.[1] ?? 0) + t * t * t * (end?.[1] ?? 0);
  };

  it("draws each provider on top of the ones below it, and no line ever crosses the one beneath", () => {
    const xs = [0.5, 1.5, 2.5, 3.5];
    const bands = [
      [10, 40, 2, 30],
      [30, 0, 45, 5],
      [5, 5, 0, 20],
    ];
    const paths = stackedSmoothLinePaths(xs, bands);
    expect(paths).toHaveLength(3);
    // The bottom provider is its own smoothed line; every line above lands on the stacked total at each reading.
    expect(paths[0]).toBe(stackedSmoothLinePaths(xs, [bands[0] ?? []])[0]);
    const knots = (d: string) => [start(d)[1], ...parse(d).map((segment) => segment[2]?.[1])];
    expect(knots(paths[1] ?? "")).toEqual([60, 60, 53, 65]);
    expect(knots(paths[2] ?? "")).toEqual([55, 55, 53, 45]);
    // Between readings an upper line stays on or above the line beneath it (smaller SVG y).
    for (let layer = 1; layer < paths.length; layer += 1) {
      const lower = parse(paths[layer - 1] ?? "");
      const upper = parse(paths[layer] ?? "");
      let lowerY0 = start(paths[layer - 1] ?? "")[1] ?? 0;
      let upperY0 = start(paths[layer] ?? "")[1] ?? 0;
      lower.forEach((segment, index) => {
        const upperSegment = upper[index] ?? [];
        for (let step = 0; step <= 20; step += 1) {
          const t = step / 20;
          expect(bezierY(upperY0, upperSegment, t)).toBeLessThanOrEqual(bezierY(lowerY0, segment, t) + 1e-6);
        }
        lowerY0 = segment[2]?.[1] ?? 0;
        upperY0 = upperSegment[2]?.[1] ?? 0;
      });
    }
  });

  it("keeps the stacked top inside the plot between readings: the axis covers the smoothed curve's own peak", () => {
    // Each band stays within its readings, but their smoothed sum peaks above the highest stacked reading (100).
    const xs = [0.5, 1.5, 2.5, 3.5];
    const bands = [
      [50, 20, 50, 20],
      [10, 0, 50, 70],
    ];
    expect(stackedCurvePeak(xs, bands)).toBeGreaterThan(103.8);
    expect(stackedCurvePeak(xs, bands)).toBeLessThan(103.9);
    expect(stackedCurvePeak([], [])).toBe(0);

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    unmount = () => {
      act(() => root.unmount());
      host.remove();
    };
    const keys = ["2026-12-07", "2026-12-08", "2026-12-09", "2026-12-10"];
    const daily: DailyTotals[] = keys.map((key, i) => {
      const codex = bands[0]?.[i] ?? 0;
      const claude = bands[1]?.[i] ?? 0;
      return {
        day: key,
        totalTokens: codex + claude,
        costUsd: 0,
        byProvider: new Map([
          ["codex", { totalTokens: codex, costUsd: 0 }],
          ["claude", { totalTokens: claude, costUsd: 0 }],
        ]),
      };
    });
    act(() => {
      root.render(
        <V1I18n>
          <UsageDailyChart providers={["codex", "claude"]} days={keys} daily={daily} metric="tokens" kind="line" />
        </V1I18n>,
      );
    });
    const top = host.querySelector('[data-usage-chart-line="claude"]')?.getAttribute("d") ?? "";
    let y0 = start(top)[1] ?? 0;
    for (const segment of parse(top)) {
      for (let step = 0; step <= 40; step += 1) expect(bezierY(y0, segment, step / 40)).toBeGreaterThanOrEqual(0);
      y0 = segment[2]?.[1] ?? 0;
    }
  });

  it("renders Line mode stacked: the upper provider's line and point sit at the column total", () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    unmount = () => {
      act(() => root.unmount());
      host.remove();
    };
    const day = (key: string, codex: number, claude: number): DailyTotals => ({
      day: key,
      totalTokens: codex + claude,
      costUsd: 0,
      byProvider: new Map([
        ["codex", { totalTokens: codex, costUsd: 0 }],
        ["claude", { totalTokens: claude, costUsd: 0 }],
      ]),
    });
    act(() => {
      root.render(
        <V1I18n>
          <UsageDailyChart
            providers={["codex", "claude"]}
            days={["2026-12-09", "2026-12-10"]}
            daily={[day("2026-12-09", 100, 100), day("2026-12-10", 300, 100)]}
            metric="tokens"
            kind="line"
          />
        </V1I18n>,
      );
    });
    // Peak 400 on a 0..400 axis: codex reaches 75% then 25% of the height, claude stacks to 50% then the top.
    expect(host.querySelector('[data-usage-chart-line="codex"]')?.getAttribute("d")).toBe("M0.5,75 C0.833,58.333 1.167,41.667 1.5,25");
    const claude = host.querySelector('[data-usage-chart-line="claude"]')?.getAttribute("d") ?? "";
    expect(claude.startsWith("M0.5,50 ")).toBe(true);
    expect(claude.endsWith(" 1.5,0")).toBe(true);
    const column = host.querySelector<HTMLElement>('[data-usage-chart-column="2026-12-10"]');
    act(() => column?.focus());
    expect(host.querySelector<HTMLElement>('[data-usage-chart-point="claude"]')?.style.bottom).toBe("100%");
    expect(host.querySelector<HTMLElement>('[data-usage-chart-point="codex"]')?.style.bottom).toBe("75%");
    // The tooltip keeps each provider's own value and the column total.
    const tip = host.querySelector("[data-usage-chart-tooltip]")?.textContent ?? "";
    expect(tip).toContain("300");
    expect(tip).toContain("400");
  });
});

