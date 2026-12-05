// @vitest-environment jsdom
// The rail's machine warning reads GOAT 2's web catalog: in Korean its title is Korean (cycle 2 S8).
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { loadWebLocale, setWebLocaleForTest } from "../../../i18n/index.ts";

const feed = vi.hoisted(() => ({ snapshot: null as unknown }));
vi.mock("./hostLoad", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./hostLoad")>()),
  useFleetLoad: () => ({ snapshot: feed.snapshot, connected: true }),
}));

import { RailHostPressureWarning } from "./RailHostPressureWarning.tsx";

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

async function warningTitle(machines: ReadonlyArray<ReturnType<typeof machine>>): Promise<string | null> {
  feed.snapshot = { machines } as unknown as FleetSnapshot;
  const container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => root!.render(createElement(RailHostPressureWarning)));
  return container.querySelector("button[data-host-pressure]")?.getAttribute("aria-label") ?? null;
}

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
});

describe("RailHostPressureWarning", () => {
  it("names one strained machine in Korean", async () => {
    setWebLocaleForTest("ko");
    await loadWebLocale("ko");
    expect(await warningTitle([machine("here", "Studio", "critical", "ok"), machine("mini", "Mini", "ok", "ok")])).toBe(
      "Studio에서 메모리가 부족해 에이전트가 느려지고 있어요",
    );
  });

  it("counts several strained machines in Korean and keeps the English source", async () => {
    setWebLocaleForTest("ko");
    await loadWebLocale("ko");
    expect(await warningTitle([machine("here", "Studio", "critical", "ok"), machine("mini", "Mini", "ok", "critical")])).toBe(
      "머신 2대를 확인해야 해요",
    );
    act(() => root?.unmount());
    setWebLocaleForTest("en");
    expect(await warningTitle([machine("here", "Studio", "critical", "ok"), machine("mini", "Mini", "ok", "critical")])).toBe(
      "2 machines need attention",
    );
  });
});
