// @vitest-environment jsdom
// The rail's machine warning reads GOAT 2's web catalog: in Korean its title is Korean (cycle 2 S8).
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { loadWebLocale, setWebLocaleForTest } from "./i18n/index.ts";

const feed = vi.hoisted(() => ({ snapshot: null as unknown }));
vi.mock("./hostLoad", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./hostLoad")>()),
  useFleetLoad: () => ({ snapshot: feed.snapshot, connected: true }),
}));

const host = vi.hoisted(() => ({
  client: {
    command: vi.fn(),
    changeOrchestration: vi.fn(),
    getSnapshot: () => ({ connection: "open", state: { cards: { t1: { activeRunId: "run-1" } } } }),
  },
}));
vi.mock("./host/HostProvider", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./host/HostProvider")>()),
  useOptionalHostClient: () => host.client,
}));
vi.mock("./providers/context.tsx", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./providers/context.tsx")>()),
  useProviderEntries: () => null,
}));
const toast = vi.hoisted(() => ({ add: vi.fn(), close: vi.fn() }));
vi.mock("./components/ui/toast.tsx", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./components/ui/toast.tsx")>()),
  toastManager: toast,
}));

import { keepAgent } from "./hostPressureActions.ts";
import { HostPressureAgents, RailHostPressureWarning } from "./RailHostPressureWarning.tsx";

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

// As after the idle preload: the agents are there when the warning opens.
beforeAll(() => HostPressureAgents.preload());

async function warningTitle(machines: ReadonlyArray<ReturnType<typeof machine>>): Promise<string | null> {
  feed.snapshot = { machines } as unknown as FleetSnapshot;
  const container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => root!.render(createElement(RailHostPressureWarning)));
  return container.querySelector("button[data-host-pressure]")?.getAttribute("aria-label") ?? null;
}

afterEach(async () => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  // Outcomes outlive the popover. Keeping an agent here clears its row, so no test starts with an earlier one's.
  host.client.command.mockResolvedValue({ ok: true, value: {} });
  for (const nodeId of ["here", "mini"]) {
    await keepAgent(host.client as never, String as never, { nodeId, name: nodeId, local: nodeId === "here" } as never, agent("t1", "A"));
  }
  vi.resetAllMocks();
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

const agent = (threadId: string, title: string, movable = true) => ({
  threadId, title, providerId: "codex", cpuPercent: 182.4, memoryRssBytes: 3 * 1024 ** 3, movable,
});
const offload = { decision: "offload", targetNodeId: "mini", targetName: "Mini", reason: "recommended", eligiblePeerCount: 1 };

type Loaded = ReturnType<typeof machine> & { sample: { topAgents?: unknown; offloadPlan?: unknown } };
function loaded(topAgents: ReadonlyArray<unknown>, offloadPlan?: unknown, nodeId = "here"): Loaded {
  const base = machine(nodeId, nodeId === "here" ? "Studio" : "Mini", "critical", "ok") as Loaded;
  base.sample.topAgents = topAgents;
  if (offloadPlan !== undefined) base.sample.offloadPlan = offloadPlan;
  return base;
}

async function openWarning(machines: ReadonlyArray<ReturnType<typeof machine>>): Promise<HTMLElement> {
  await warningTitle(machines);
  await act(async () => document.querySelector<HTMLElement>("button[data-host-pressure]")!.click());
  return document.body;
}
const one = (selector: string) => document.querySelector<HTMLElement>(selector);
const settle = () => act(async () => { await Promise.resolve(); await Promise.resolve(); });

describe("the heaviest agents", () => {
  it("shows what each uses, with Force stop and Move to the machine the host named", async () => {
    setWebLocaleForTest("en");
    const body = await openWarning([loaded([agent("t1", "Fix the parser"), agent("t2", "Bot work", false)], offload)]);
    const rows = [...body.querySelectorAll("[data-host-pressure-agent]")];
    expect(rows.map((row) => row.getAttribute("data-host-pressure-agent"))).toEqual(["t1", "t2"]);
    expect(rows[0]!.textContent).toContain("182% CPU · 3.00 GB");
    expect(rows[0]!.querySelector("[data-host-pressure-move]")?.textContent).toBe("Move to Mini");
    expect(rows[1]!.querySelector("[data-host-pressure-move]")).toBeNull();
    expect(rows[1]!.querySelector("[data-host-pressure-stop]")?.getAttribute("aria-label")).toBe("Force stop: Bot work");
    expect(one("[data-host-pressure-stay]")).toBeNull();
  });

  it("says once that no machine has room, and shows nothing for a host that measures none", async () => {
    setWebLocaleForTest("en");
    await openWarning([loaded([agent("t1", "A"), agent("t2", "B")], { decision: "stay_local", reason: "no_candidates", eligiblePeerCount: 0 })]);
    expect(document.querySelectorAll("[data-host-pressure-stay]")).toHaveLength(1);
    expect(one("[data-host-pressure-move]")).toBeNull();
    act(() => root?.unmount());
    document.body.innerHTML = "";
    await openWarning([machine("here", "Studio", "critical", "ok")]);
    expect(one("[data-host-pressure-agents]")).toBeNull();
  });

  it("force stops the run the person sees here, dims the row meanwhile and shows a refusal", async () => {
    setWebLocaleForTest("en");
    let answer: (value: unknown) => void = () => {};
    host.client.changeOrchestration.mockImplementation(() => new Promise((resolve) => { answer = resolve; }));
    await openWarning([loaded([agent("t1", "A")], offload)]);
    await act(async () => one("[data-host-pressure-stop]")!.click());
    expect(host.client.changeOrchestration).toHaveBeenCalledWith({
      op: "force_stop", input: { threadId: "t1", reason: "Force stop", runId: "run-1" },
    });
    expect(one("[data-host-pressure-stop]")!.textContent).toBe("Stopping…");
    expect((one("[data-host-pressure-stop]") as HTMLButtonElement).disabled).toBe(true);
    expect((one("[data-host-pressure-move]") as HTMLButtonElement).disabled).toBe(true);
    answer({ ok: false, error: { message: "It is gone." } });
    await settle();
    expect(one("[aria-live]")!.textContent).toBe("It is gone.");
    expect((one("[data-host-pressure-stop]") as HTMLButtonElement).disabled).toBe(false);
  });

  it("sends another machine its ordinary stop", async () => {
    setWebLocaleForTest("en");
    host.client.command.mockResolvedValue({ ok: true, value: {} });
    await openWarning([machine("here", "Studio", "ok", "ok"), loaded([agent("t1", "A")], undefined, "mini")]);
    expect(one("[data-host-pressure-stop]")!.textContent).toBe("Stop");
    await act(async () => one("[data-host-pressure-stop]")!.click());
    expect(host.client.command).toHaveBeenCalledWith({ type: "stop_thread", threadId: "t1", machine: { nodeId: "mini", name: "Mini" } });
  });

  it("moves an agent, asking the same request again until the host says it moved", async () => {
    vi.useFakeTimers();
    try {
      setWebLocaleForTest("en");
      const phase = (value: object) => ({ ok: true, value: { threadOffload: { threadId: "t1", targetNodeId: "mini", ...value } } });
      host.client.command
        .mockResolvedValueOnce(phase({ phase: "checking" }))
        .mockResolvedValueOnce({ ok: false, error: { message: "timed out" } })
        .mockResolvedValueOnce(phase({ phase: "moved", newThreadId: "t9" }));
      await openWarning([loaded([agent("t1", "A")], offload)]);
      await act(async () => { one("[data-host-pressure-move]")!.click(); await vi.advanceTimersByTimeAsync(0); });
      expect(one("[data-host-pressure-move]")!.textContent).toBe("Moving…");
      await act(async () => { await vi.advanceTimersByTimeAsync(4100); });
      const calls = host.client.command.mock.calls;
      expect(calls).toHaveLength(3);
      expect(calls[0]![0]).toEqual({ type: "offload_thread", threadId: "t1", sourceNodeId: "here", targetNodeId: "mini" });
      expect(new Set(calls.map((call) => call[1])).size).toBe(1);
      expect(toast.add).toHaveBeenCalledWith(expect.objectContaining({ type: "success", title: "A continues on Mini" }));
    } finally {
      vi.useRealTimers();
    }
  });

  it("offers to try again or keep the agent when the target's answer was lost", async () => {
    setWebLocaleForTest("en");
    host.client.command.mockResolvedValue({
      ok: true, value: { threadOffload: { threadId: "t1", targetNodeId: "mini", phase: "starting", message: "The answer was lost." } },
    });
    await openWarning([loaded([agent("t1", "A")], offload)]);
    await act(async () => one("[data-host-pressure-move]")!.click());
    await settle();
    expect(one("[aria-live]")!.textContent).toBe("The answer was lost.");
    const keep = [...document.querySelectorAll("button")].find((button) => button.textContent === "Keep it here")!;
    host.client.command.mockResolvedValue({ ok: true, value: { threadOffload: { threadId: "t1", targetNodeId: "mini", phase: "abandoned" } } });
    await act(async () => keep.click());
    await settle();
    expect(host.client.command).toHaveBeenLastCalledWith(expect.objectContaining({ type: "offload_thread", abandon: true }));
    expect(one("[data-host-pressure-move]")).not.toBeNull();
  });

  it("keeps asking about an unconfirmed move in a toast, and trying again is a new request", async () => {
    setWebLocaleForTest("en");
    const answer = (value: object) => ({ ok: true, value: { threadOffload: { threadId: "t1", targetNodeId: "mini", ...value } } });
    toast.add.mockReturnValue("question");
    host.client.command.mockResolvedValue(answer({ phase: "starting", message: "Mini did not confirm." }));
    await openWarning([loaded([agent("t1", "A")], offload)]);
    await act(async () => one("[data-host-pressure-move]")!.click());
    await settle();
    const asked = host.client.command.mock.calls[0]![1];
    const question = toast.add.mock.calls.at(-1)![0];
    expect(question).toMatchObject({ type: "warning", title: "A may be running on Mini", description: "Mini did not confirm.", timeout: 0 });
    expect(question.data.secondaryActionProps.children).toBe("Keep it here");
    // The host is asking the target right now: the question stays and the person is told.
    host.client.command.mockResolvedValue({ ok: false, error: { message: "The move is still running." } });
    await act(async () => question.data.secondaryActionProps.onClick());
    await settle();
    expect(toast.close).not.toHaveBeenCalled();
    expect(toast.add).toHaveBeenLastCalledWith(expect.objectContaining({ type: "error", description: "The move is still running." }));
    host.client.command.mockClear();
    host.client.command.mockResolvedValue(answer({ phase: "moved", newThreadId: "t9" }));
    await act(async () => question.actionProps.onClick());
    await settle();
    expect(toast.close).toHaveBeenCalledWith("question");
    expect(host.client.command.mock.calls[0]![1]).not.toBe(asked);
    expect(toast.add).toHaveBeenLastCalledWith(expect.objectContaining({ type: "success", title: "A continues on Mini" }));
  });

  it("shows a refused move on its row", async () => {
    setWebLocaleForTest("en");
    host.client.command.mockResolvedValue({ ok: false, error: { message: "That machine no longer fits." } });
    await openWarning([loaded([agent("t1", "A")], offload)]);
    await act(async () => one("[data-host-pressure-move]")!.click());
    await settle();
    expect(host.client.command).toHaveBeenCalledTimes(1);
    expect(one("[aria-live]")!.textContent).toBe("That machine no longer fits.");
  });

  it("has every text in all nine languages", async () => {
    const files = import.meta.glob<Record<string, string>>("./i18n/translations/*/rail.hostPressureAgents.json", { eager: true, import: "default" });
    const catalogs = Object.values(files);
    expect(catalogs).toHaveLength(9);
    const english = Object.entries(files).find(([path]) => path.includes("/en/"))![1];
    const keys = Object.keys(english).filter((key) => key.startsWith("rail.hostPressureAgents."));
    const holes = (text: string) => [...text.matchAll(/\{\w+\}/g)].map((match) => match[0]).sort();
    for (const catalog of catalogs) {
      for (const key of keys) expect(holes(catalog[key] ?? ""), key).toEqual(holes(english[key]!));
    }
  });
});
