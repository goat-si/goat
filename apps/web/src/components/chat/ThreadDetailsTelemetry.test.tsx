// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { loadWebLocale, setWebLocaleForTest } from "../../i18n/index.ts";

const feed = vi.hoisted(() => ({ snapshot: null as unknown, useFleetLoadSpy: vi.fn() }));
vi.mock("../../hostLoad", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../hostLoad")>()),
  useFleetLoad: (enabled = true) => {
    feed.useFleetLoadSpy(enabled);
    return { snapshot: enabled ? feed.snapshot : null, connected: enabled };
  },
}));

import { V1I18n } from "../../i18n.tsx";
import {
  shortQuotaWindowLabel,
  splitQuotaWindowLabel,
  quotaTone,
  pickTightestQuotaWindow,
  ThreadDetailsTelemetryStrip,
  type QuotaWindowMetric,
} from "./ThreadDetailsTelemetry.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function sampleMachine(opts: {
  cpuPercent?: number;
  memoryUsedBytes?: number;
  memoryTotalBytes?: number;
  diskAvailableBytes?: number;
  diskTotalBytes?: number;
  memoryLevel?: "ok" | "elevated" | "critical";
  cpuLevel?: "ok" | "elevated" | "critical";
  diskLevel?: "ok" | "elevated" | "critical";
}) {
  const since = "2026-12-06T00:00:00Z";
  const reasons = [
    ...(opts.memoryLevel && opts.memoryLevel !== "ok"
      ? [{ signal: "memory", level: opts.memoryLevel, message: "memory high" }]
      : []),
    ...(opts.cpuLevel && opts.cpuLevel !== "ok"
      ? [{ signal: "cpu", level: opts.cpuLevel, message: "cpu high" }]
      : []),
  ];
  const level =
    opts.memoryLevel === "critical" || opts.cpuLevel === "critical" || opts.diskLevel === "critical"
      ? "critical"
      : opts.memoryLevel === "elevated" || opts.cpuLevel === "elevated" || opts.diskLevel === "elevated"
        ? "elevated"
        : "ok";
  return {
    status: { machine: { nodeId: "here", name: "Studio" }, state: "online", path: null, protocolVersion: 1 },
    sample: {
      cpuPercent: opts.cpuPercent ?? 13,
      memoryUsedBytes: opts.memoryUsedBytes ?? 39.2 * 1024 ** 3,
      memoryTotalBytes: opts.memoryTotalBytes ?? 64 * 1024 ** 3,
      loadPerCore: 0.2,
      disk: {
        level: opts.diskLevel ?? "ok",
        since,
        availableBytes: opts.diskAvailableBytes ?? 290 * 1024 ** 3,
        totalBytes: opts.diskTotalBytes ?? 1000 * 1024 ** 3,
      },
      maxThreads: null,
      heavySlots: 0,
      pressure: { level, since, reasons, loadPerCore: 0.2, eventLoopDelayMs: null },
      admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
    },
  };
}

let root: Root | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
});

describe("ThreadDetailsTelemetry Option D helpers", () => {
  it("shortens common quota window labels for the 280px capsule", () => {
    expect(shortQuotaWindowLabel("Gemini Models · 5-hour")).toBe("5h");
    expect(shortQuotaWindowLabel("Gemini Models · Weekly")).toBe("7d");
    expect(shortQuotaWindowLabel("Claude · 7-day")).toBe("7d");
    expect(shortQuotaWindowLabel("Codex · Daily")).toBe("1d");
    expect(shortQuotaWindowLabel("Monthly")).toBe("1mo");
    expect(shortQuotaWindowLabel("Burst · 15-min")).toBe("15m");
    expect(shortQuotaWindowLabel("30-minute")).toBe("30m");
  });

  it("splits composite quota window labels so Weekly and 5-hour suffixes stay visible", () => {
    expect(splitQuotaWindowLabel("Claude and GPT models · Weekly")).toEqual({
      prefix: "Claude and GPT models",
      suffix: "Weekly",
    });
    expect(splitQuotaWindowLabel("Claude and GPT models · 5-hour")).toEqual({
      prefix: "Claude and GPT models",
      suffix: "5-hour",
    });
    expect(splitQuotaWindowLabel("5-hour")).toEqual({
      prefix: "5-hour",
      suffix: null,
    });
  });

  it("maps remaining quota percentages to restrained semantic tones and clamps NaN", () => {
    expect(quotaTone(86)).toBeNull();
    expect(quotaTone(43)).toBeNull();
    expect(quotaTone(20)).toBe("elevated");
    expect(quotaTone(11)).toBe("elevated");
    expect(quotaTone(10)).toBe("critical");
    expect(quotaTone(0)).toBe("critical");
    expect(quotaTone(Number.NaN)).toBe("critical");
  });

  it("picks the tightest finite quota window even when an entry has NaN", () => {
    const windows: QuotaWindowMetric[] = [
      { id: "bad", label: "Broken", shortLabel: "?", remaining: Number.NaN },
      { id: "wk", label: "Gemini Models · Weekly", shortLabel: "7d", remaining: 86 },
      { id: "5h", label: "Gemini Models · 5-hour", shortLabel: "5h", remaining: 43 },
    ];
    expect(pickTightestQuotaWindow(windows)?.id).toBe("5h");
  });
});

describe("ThreadDetailsTelemetryStrip Option D rendering", () => {
  it("combines Quota and Machine Load into a single 1-line strip with silent rings when healthy and alert badge when strained", async () => {
    setWebLocaleForTest("ko");
    await loadWebLocale("ko");
    feed.snapshot = { machines: [sampleMachine({})] } as unknown as FleetSnapshot;
    const windows: QuotaWindowMetric[] = [
      { id: "wk", label: "Gemini Models · Weekly", shortLabel: "Wk", remaining: 86, resetsIn: "resets in 3d" },
      { id: "5h", label: "Gemini Models · 5-hour", shortLabel: "5h", remaining: 43, resetsIn: "resets in 2h" },
    ];
    const container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);

    await act(async () =>
      root!.render(
        createElement(
          V1I18n,
          null,
          createElement(ThreadDetailsTelemetryStrip, { quotaWindows: windows, machineNodeId: null, showMachineLoad: true }),
        ),
      ),
    );

    // Exactly one ThreadDetailsSection wrapping both capsules.
    expect(container.querySelectorAll("section")).toHaveLength(1);
    const quotaTrigger = container.querySelector<HTMLElement>("[data-telemetry-quota]");
    const hostTrigger = container.querySelector<HTMLElement>("[data-machine-load='local']");
    expect(quotaTrigger?.textContent).toContain("43%");
    expect(quotaTrigger?.textContent).toContain("5h");
    // When healthy, the Host capsule shows 3 micro rings with no noisy text.
    expect(hostTrigger?.querySelectorAll("svg")).toHaveLength(3);
    expect(hostTrigger?.textContent?.trim()).toBe("");
    // Accessible label carries localized full summary.
    expect(hostTrigger?.getAttribute("aria-label")).toContain("CPU");
    expect(hostTrigger?.getAttribute("aria-label")).toContain("디스크");
    expect(hostTrigger?.getAttribute("aria-label")).toContain("GB 남음");

    // Under critical memory pressure, the Host capsule surfaces the strained metric inline.
    feed.snapshot = {
      machines: [
        sampleMachine({
          memoryUsedBytes: 59.5 * 1024 ** 3,
          memoryTotalBytes: 64 * 1024 ** 3,
          memoryLevel: "critical",
        }),
      ],
    } as unknown as FleetSnapshot;
    await act(async () =>
      root!.render(
        createElement(
          V1I18n,
          null,
          createElement(ThreadDetailsTelemetryStrip, { quotaWindows: windows, machineNodeId: null, showMachineLoad: true }),
        ),
      ),
    );
    const strainedHost = container.querySelector<HTMLElement>("[data-machine-load='local']");
    expect(strainedHost?.textContent).toContain("93%");
    expect(strainedHost?.textContent).toContain("Memory");

    // Passing showMachineLoad={false} disables the live fleet subscription.
    feed.useFleetLoadSpy.mockClear();
    await act(async () =>
      root!.render(
        createElement(
          V1I18n,
          null,
          createElement(ThreadDetailsTelemetryStrip, { quotaWindows: windows, machineNodeId: null, showMachineLoad: false }),
        ),
      ),
    );
    expect(feed.useFleetLoadSpy).toHaveBeenCalledWith(false);
    expect(container.querySelector("[data-machine-load]")).toBeNull();
  });

  it("renders nothing when neither quota windows nor live machine sample exist", async () => {
    feed.snapshot = null;
    const container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    await act(async () =>
      root!.render(
        createElement(
          V1I18n,
          null,
          createElement(ThreadDetailsTelemetryStrip, { quotaWindows: [], machineNodeId: null, showMachineLoad: true }),
        ),
      ),
    );
    expect(container.innerHTML).toBe("");
  });

  it("includes quotaAccountLabel in the trigger aria-label when provided", async () => {
    feed.snapshot = null;
    const windows: QuotaWindowMetric[] = [
      { id: "wk", label: "Gemini Models · Weekly", shortLabel: "7d", remaining: 94, resetsIn: "resets in 5d" },
    ];
    const container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    await act(async () =>
      root!.render(
        createElement(
          V1I18n,
          null,
          createElement(ThreadDetailsTelemetryStrip, {
            quotaWindows: windows,
            quotaAccountLabel: "Mac Studio · Work Google",
            machineNodeId: null,
            showMachineLoad: false,
          }),
        ),
      ),
    );
    const quotaTrigger = container.querySelector<HTMLElement>("[data-telemetry-quota]");
    expect(quotaTrigger?.getAttribute("aria-label")).toContain("(Mac Studio · Work Google)");
    expect(quotaTrigger?.textContent).toContain("94%");
  });
});
