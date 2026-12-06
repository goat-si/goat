// @vitest-environment jsdom
// The thread details' machine load reads GOAT 2's web catalog: in Korean its labels are Korean (cycle 2 S8).
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index.ts";

const feed = vi.hoisted(() => ({ snapshot: null as unknown }));
vi.mock("../../goat2/hostLoad", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../goat2/hostLoad")>()),
  useFleetLoad: () => ({ snapshot: feed.snapshot, connected: true }),
}));

import { V1I18n } from "../../goat2/i18n.tsx";
import { ThreadDetailsMachineLoad } from "./ThreadDetailsMachineLoad.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function machine(nodeId: string, name: string, memory: "critical" | "ok", disk: "critical" | "ok") {
  const since = "2026-12-05T00:00:00Z";
  return {
    status: { machine: { nodeId, name }, state: "online", path: nodeId === "here" ? null : "relay", protocolVersion: 1 },
    sample: {
      cpuPercent: 12,
      memoryUsedBytes: 1,
      memoryTotalBytes: 2,
      loadPerCore: 0.1,
      disk: { level: disk, since, availableBytes: 5 * 1024 ** 3, totalBytes: 100 * 1024 ** 3 },
      maxThreads: null,
      heavySlots: 0,
      pressure: {
        level: memory,
        since,
        reasons: memory === "critical" ? [{ signal: "memory", level: "critical", message: "memory is high" }] : [],
        loadPerCore: 0.1,
        eventLoopDelayMs: null,
      },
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

describe("ThreadDetailsMachineLoad", () => {
  it("shows its title and rows in Korean", async () => {
    setWebLocaleForTest("ko");
    await loadWebLocale("ko");
    feed.snapshot = { machines: [machine("here", "Studio", "ok", "ok")] } as unknown as FleetSnapshot;
    const container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => root!.render(createElement(V1I18n, null, createElement(ThreadDetailsMachineLoad, { nodeId: null }))));
    expect(container.querySelector("section")?.getAttribute("aria-label")).toBe("머신 부하");
    const capsule = container.querySelector<HTMLElement>("[data-machine-load='local']");
    expect(capsule).not.toBeNull();
    expect(capsule?.querySelectorAll("svg")).toHaveLength(3);
    const label = capsule?.getAttribute("aria-label") ?? "";
    expect(label).toContain("CPU");
    expect(label).toContain("디스크");
    expect(label).toContain("GB 남음");
  });
});
