// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import type { RoutineEntry, RoutinesListResult, RoutinesMutationResult, RoutinesStorePort } from "../settings/routines/types.ts";
import { BotOverviewRoutines, BOT_ROUTINES_REFRESH_MS, BOT_ROUTINES_ROW_LIMIT, type BotOverviewRoutinesProps } from "./BotOverviewRoutines.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function render(props: BotOverviewRoutinesProps) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const rerender = (next: BotOverviewRoutinesProps) => act(() => root.render(createElement(BotOverviewRoutines, next)));
  rerender(props);
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return { host, rerender };
}

function routine(id: string, patch: Partial<RoutineEntry> = {}): RoutineEntry {
  return {
    id,
    title: `Routine ${id}`,
    prompt: "Check the build",
    enabled: true,
    schedule: { type: "interval", everyMs: 3_600_000 },
    nextRunAt: null,
    lastRunAt: null,
    lastRunStatus: "never",
    lastRunError: null,
    lastRunThreadId: null,
    boundThreadId: "t-bot",
    notificationPolicy: "important_updates",
    projectTitle: null,
    createdBy: "user",
    createdByThreadId: null,
    createdByThreadTitle: null,
    createdAt: "2026-12-01T00:00:00Z",
    ...patch,
  };
}

function fakeStore(list: () => Promise<RoutinesListResult>, toggle?: (id: string, enabled: boolean) => Promise<RoutinesMutationResult<RoutineEntry>>) {
  const unused = () => Promise.reject(new Error("not used by the Home card"));
  return {
    listRoutines: vi.fn(list),
    setRoutineEnabled: vi.fn(toggle ?? (() => Promise.resolve({ ok: true } as const))),
    createRoutine: vi.fn(unused),
    updateRoutine: vi.fn(unused),
    runRoutineNow: vi.fn(unused),
    deleteRoutine: vi.fn(unused),
  } satisfies RoutinesStorePort;
}

const NOW = () => new Date("2026-12-04T12:00:00Z");
/** The bot chat these routines belong to (the bot's sessionThreadId). */
const BOT = "t-bot";

function switches(host: HTMLElement) {
  return [...host.querySelectorAll<HTMLButtonElement>('button[role="switch"]')];
}

describe("BotOverviewRoutines", () => {
  it("shows mode, active hours and a missed run in the bot card", async () => {
    setWebLocaleForTest("en");
    const item = routine("missed", { schedule: { type: "fixed_time", timeOfDay: "09:00" }, routineMode: "work", activeHours: { start: "09:00", end: "17:00", timezone: "UTC" }, missedAt: "2026-12-01T09:00:00Z" } as never);
    const store = fakeStore(() => Promise.resolve({ ok: true, routines: [item] }));
    const { host, rerender } = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn(), showMissed: true });
    await flush();
    expect(host.textContent).toContain("Work routine");
    expect(host.textContent).toContain("09:00–17:00");
    expect(host.textContent).toContain("Missed");
    expect((host.querySelector("[data-routine-missed]") as HTMLElement)?.style.color).not.toContain("danger");
    expect(host.textContent).not.toContain("Failed");
    rerender({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn() });
    expect(host.querySelector("[data-routine-missed]")).toBeNull();
  });

  it("shows the count and the latest missed day in the routine time zone", async () => {
    setWebLocaleForTest("en");
    const item = routine("missed", { schedule: { type: "fixed_time", timeOfDay: "09:00" }, missedAt: "2000-01-04T14:00:00Z", missedCount: 2, timeZone: "America/New_York" });
    const store = fakeStore(() => Promise.resolve({ ok: true, routines: [item] }));
    const { host } = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn(), showMissed: true });
    await flush();
    const line = host.querySelector<HTMLElement>("[data-routine-missed]");
    expect(line?.textContent).toContain("Missed 2 runs");
    expect(line?.textContent).toContain("Tue 9:00 AM");
    expect(line?.style.color).toBe("var(--goat2-muted, #5D5D5D)");
  });
  it("lists five routines with a schedule switch and last-run text, and Show more reveals the rest", async () => {
    setWebLocaleForTest("en");
    const routines = [
      routine("r1", { lastRunStatus: "succeeded", lastRunAt: "2026-12-04T09:30:00Z" }),
      routine("r2", { lastRunStatus: "failed", lastRunAt: "2026-12-03T09:30:00Z" }),
      routine("r3", { enabled: false }),
      routine("r4"),
      routine("r5"),
      routine("r6"),
      routine("r7"),
    ];
    const store = fakeStore(() => Promise.resolve({ ok: true, routines }));
    const { host } = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn() });
    await flush();
    expect(BOT_ROUTINES_ROW_LIMIT).toBe(5);
    expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(5);
    expect(host.querySelector("[data-routines-count]")?.textContent).toBe("7");
    const sw = switches(host);
    expect(sw.map((s) => s.getAttribute("aria-checked"))).toEqual(["true", "true", "false", "true", "true"]);
    expect(sw[0]?.getAttribute("aria-label")).toBe("Run Routine r1 on schedule");
    const status = (id: string) => host.querySelector(`[data-routine-row="${id}"] [data-routine-status]`)?.textContent ?? "";
    expect(status("r1")).toContain("Last run succeeded");
    expect(status("r2")).toContain("Last run failed");
    expect(status("r3")).toContain("Paused");
    expect(status("r4")).toContain("Not run yet");
    expect(status("r1")).toContain("Every hour");
    expect(host.querySelector('[data-routine-row="r1"] [data-routine-glyph]')?.getAttribute("data-routine-glyph")).toBe("succeeded");
    expect(host.querySelector('[data-routine-row="r2"] [data-routine-glyph]')?.getAttribute("data-routine-glyph")).toBe("failed");

    const more = host.querySelector<HTMLButtonElement>("button[data-routines-more]");
    expect(more?.textContent).toBe("Show 2 more");
    expect(more?.getAttribute("aria-expanded")).toBe("false");
    act(() => more?.click());
    expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(7);
    expect(more?.textContent).toBe("Show less");
    expect(more?.getAttribute("aria-expanded")).toBe("true");
  });

  it("sends the enable command from the switch and shows the host's answer", async () => {
    setWebLocaleForTest("en");
    let resolveToggle: (value: RoutinesMutationResult<RoutineEntry>) => void = () => {};
    const store = fakeStore(
      () => Promise.resolve({ ok: true, routines: [routine("r1")] }),
      () => new Promise((resolve) => { resolveToggle = resolve; }),
    );
    const { host } = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn() });
    await flush();
    const sw = switches(host)[0];
    act(() => sw?.click());
    expect(store.setRoutineEnabled).toHaveBeenCalledWith("r1", false);
    expect(sw?.disabled).toBe(true);
    expect(sw?.getAttribute("aria-busy")).toBe("true");
    await act(async () => {
      resolveToggle({ ok: true, routine: routine("r1", { enabled: false }) });
      await Promise.resolve();
    });
    expect(switches(host)[0]?.getAttribute("aria-checked")).toBe("false");
    expect(switches(host)[0]?.disabled).toBe(false);
    expect(host.querySelector('[data-routine-row="r1"] [data-routine-status]')?.textContent).toContain("Paused");
  });

  it("keeps the old state and says why when the host refuses the toggle", async () => {
    setWebLocaleForTest("en");
    const store = fakeStore(
      () => Promise.resolve({ ok: true, routines: [routine("r1")] }),
      () => Promise.resolve({ ok: false, message: "scheduler busy" }),
    );
    const { host } = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn() });
    await flush();
    act(() => switches(host)[0]?.click());
    await flush();
    expect(switches(host)[0]?.getAttribute("aria-checked")).toBe("true");
    expect(host.querySelector('[data-routine-row="r1"] [role="alert"]')?.textContent).toBe("Couldn't update Routine r1: scheduler busy");
  });

  it("shows a skeleton while loading, never the empty state", () => {
    setWebLocaleForTest("en");
    const store = fakeStore(() => new Promise(() => {}));
    const { host } = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn() });
    const loading = host.querySelector('[data-routines-loading][role="status"]');
    expect(loading?.getAttribute("aria-label")).toBe("Loading routines");
    expect(loading?.getAttribute("aria-busy")).toBe("true");
    expect(host.querySelector("[data-routines-empty]")).toBeNull();
  });

  it("explains an empty list and New routine opens Routines", async () => {
    setWebLocaleForTest("en");
    const onOpenRoutines = vi.fn();
    const store = fakeStore(() => Promise.resolve({ ok: true, routines: [] }));
    const { host } = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines });
    await flush();
    expect(host.querySelector("[data-routines-empty]")?.textContent).toBe("No routines yet.");
    expect(host.querySelector("[data-routines-empty-hint]")?.textContent).toBe("Create one to run a prompt in this chat on a schedule.");
    const create = host.querySelector<HTMLButtonElement>("button[data-routines-new]");
    expect(create?.getAttribute("aria-label")).toBe("New routine, opens Routines");
    act(() => create?.click());
    expect(onOpenRoutines).toHaveBeenCalledTimes(1);
  });

  it("shows an alert with Retry on a load error, and Retry loads again", async () => {
    setWebLocaleForTest("en");
    let calls = 0;
    const store = fakeStore(() => {
      calls += 1;
      return calls === 1 ? Promise.resolve({ ok: false, kind: "error", message: "boom" }) : Promise.resolve({ ok: true, routines: [routine("r1")] });
    });
    const { host } = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn() });
    await flush();
    const alert = host.querySelector('[data-routines-error][role="alert"]');
    expect(alert?.textContent).toContain("Couldn't load routines.");
    expect(host.querySelector("[data-routines-empty]")).toBeNull();
    act(() => host.querySelector<HTMLButtonElement>("button[data-routines-retry]")?.click());
    await flush();
    expect(store.listRoutines).toHaveBeenCalledTimes(2);
    expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(1);
    expect(host.querySelector("[data-routines-error]")).toBeNull();
  });

  it("says the host is out of reach when offline without asking it, and keeps saved rows read-only after a drop", async () => {
    setWebLocaleForTest("en");
    const store = fakeStore(() => Promise.resolve({ ok: true, routines: [routine("r1")] }));
    const offline = render({ store, botThreadId: BOT, connection: "offline", now: NOW, onOpenRoutines: vi.fn() });
    expect(store.listRoutines).not.toHaveBeenCalled();
    expect(offline.host.querySelector('[data-routines-offline][role="status"]')?.textContent).toBe(
      "Can't reach your host. Routines show here when it reconnects.",
    );
    cleanup?.();
    cleanup = null;

    const live = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn() });
    await flush();
    live.rerender({ store, botThreadId: BOT, connection: "offline", now: NOW, onOpenRoutines: vi.fn() });
    expect(live.host.querySelector('[data-routines-offline][role="status"]')?.textContent).toBe("Offline · showing saved routines");
    expect(live.host.querySelectorAll("[data-routine-row]")).toHaveLength(1);
    expect(switches(live.host)[0]?.disabled).toBe(true);
    live.rerender({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn() });
    await flush();
    expect(store.listRoutines).toHaveBeenCalledTimes(2);
    expect(switches(live.host)[0]?.disabled).toBe(false);
  });

  it("says when the host does not support routines", async () => {
    setWebLocaleForTest("en");
    const store = fakeStore(() => Promise.resolve({ ok: false, kind: "unavailable" }));
    const { host } = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn() });
    await flush();
    expect(host.querySelector('[data-routines-unavailable][role="status"]')?.textContent).toBe("This host doesn't support routines.");
    expect(host.querySelector("[data-routines-empty]")).toBeNull();
  });

  it("spins a running routine's glyph only while it is visible", async () => {
    setWebLocaleForTest("en");
    const store = fakeStore(() => Promise.resolve({ ok: true, routines: [routine("r1", { lastRunStatus: "running" })] }));
    const { host } = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn() });
    await flush();
    const glyph = host.querySelector<HTMLElement>('[data-routine-row="r1"] [data-routine-glyph="running"]');
    expect(glyph?.classList.contains("goat2-visible-animate-spin")).toBe(true);
    expect(glyph?.style.getPropertyValue("--visible-animation-state")).toBe("paused");
    expect(host.querySelector('[data-routine-row="r1"] [data-routine-status]')?.textContent).toContain("Running now");
  });

  it("localizes in Korean", async () => {
    setWebLocaleForTest("ko");
    const store = fakeStore(() => Promise.resolve({ ok: true, routines: [routine("r1", { enabled: false })] }));
    const { host } = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn() });
    await flush();
    expect(host.querySelector('[data-routine-row="r1"] [data-routine-status]')?.textContent).toContain("일시정지");
    expect(switches(host)[0]?.getAttribute("aria-label")).toBe("Routine r1 예약 실행");
  });
});

describe("BotOverviewRoutines across stores and over time", () => {
  it("drops another store's rows, switches and late answers when the store changes", async () => {
    setWebLocaleForTest("en");
    let resolveOld: (value: RoutinesMutationResult<RoutineEntry>) => void = () => {};
    const oldStore = fakeStore(
      () => Promise.resolve({ ok: true, routines: [routine("r1", { title: "Old host routine" })] }),
      () => new Promise((resolve) => { resolveOld = resolve; }),
    );
    let resolveNewList: (value: RoutinesListResult) => void = () => {};
    const newStore = fakeStore(() => new Promise((resolve) => { resolveNewList = resolve; }));
    const { host, rerender } = render({ store: oldStore, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn() });
    await flush();
    act(() => switches(host)[0]?.click());
    expect(oldStore.setRoutineEnabled).toHaveBeenCalledWith("r1", false);

    rerender({ store: newStore, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn() });
    // Nothing of the old host is left to click while the new one loads.
    expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(0);
    expect(switches(host)).toHaveLength(0);
    expect(host.querySelector("[data-routines-loading]")).not.toBeNull();

    await act(async () => {
      resolveOld({ ok: true, routine: routine("r1", { title: "Old host routine", enabled: false }) });
      resolveNewList({ ok: true, routines: [routine("r1", { title: "New host routine" })] });
      await Promise.resolve();
      await Promise.resolve();
    });
    // The same id on the new host keeps its own state; the old host's answer did not land on it.
    expect(host.querySelector('[data-routine-row="r1"]')?.textContent).toContain("New host routine");
    expect(switches(host)[0]?.getAttribute("aria-checked")).toBe("true");
    expect(switches(host)[0]?.disabled).toBe(false);
    expect(newStore.setRoutineEnabled).not.toHaveBeenCalled();
  });

  it("asks again every refresh period while visible and when the window shows again, never while hidden", async () => {
    vi.useFakeTimers();
    let visibility: DocumentVisibilityState = "visible";
    const visibilitySpy = vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visibility);
    try {
      setWebLocaleForTest("en");
      let calls = 0;
      const store = fakeStore(() => {
        calls += 1;
        return Promise.resolve({ ok: true, routines: [routine("r1", { lastRunStatus: calls === 1 ? "running" : "succeeded" })] });
      });
      const { host } = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn() });
      await flush();
      expect(store.listRoutines).toHaveBeenCalledTimes(1);
      expect(host.querySelector('[data-routine-row="r1"] [data-routine-status]')?.textContent).toContain("Running now");

      await act(async () => {
        vi.advanceTimersByTime(BOT_ROUTINES_REFRESH_MS);
        await Promise.resolve();
      });
      await flush();
      expect(store.listRoutines).toHaveBeenCalledTimes(2);
      expect(host.querySelector('[data-routine-row="r1"] [data-routine-status]')?.textContent).toContain("Last run succeeded");

      visibility = "hidden";
      await act(async () => {
        vi.advanceTimersByTime(BOT_ROUTINES_REFRESH_MS * 2);
        await Promise.resolve();
      });
      expect(store.listRoutines).toHaveBeenCalledTimes(2);

      visibility = "visible";
      await act(async () => {
        document.dispatchEvent(new Event("visibilitychange"));
        await Promise.resolve();
      });
      expect(store.listRoutines).toHaveBeenCalledTimes(3);
    } finally {
      visibilitySpy.mockRestore();
      vi.useRealTimers();
    }
  });

  it("keeps the shown rows when a background refresh fails", async () => {
    vi.useFakeTimers();
    try {
      setWebLocaleForTest("en");
      let calls = 0;
      const store = fakeStore(() => {
        calls += 1;
        return calls === 1 ? Promise.resolve({ ok: true, routines: [routine("r1")] }) : Promise.resolve({ ok: false, kind: "error", message: "blip" });
      });
      const { host } = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn() });
      await flush();
      await act(async () => {
        vi.advanceTimersByTime(BOT_ROUTINES_REFRESH_MS);
        await Promise.resolve();
      });
      await flush();
      expect(store.listRoutines).toHaveBeenCalledTimes(2);
      expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(1);
      expect(host.querySelector("[data-routines-error]")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("BotOverviewRoutines belongs to one bot", () => {
  // What the user saw on every bot's Home: a coordinator thread's cron, an unbound host routine and another bot's.
  const hostRoutines = () => [
    routine("mine", { title: "Morning brief", boundThreadId: BOT }),
    routine("inbox", { title: "레인 받은편지함", boundThreadId: "t-coordinator" }),
    routine("nightly", { title: "mac-studio: Nightly update", boundThreadId: null }),
    routine("sweep", { title: "GOAT2 unblock sweep", boundThreadId: "t-coding-thread" }),
    routine("theirs", { title: "Other bot digest", boundThreadId: "t-other-bot" }),
  ];

  it("shows only routines bound to this bot's chat and reports only their count", async () => {
    setWebLocaleForTest("en");
    const onRoutineCount = vi.fn();
    const store = fakeStore(() => Promise.resolve({ ok: true, routines: hostRoutines() }));
    const { host } = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn(), onRoutineCount });
    await flush();
    expect([...host.querySelectorAll("[data-routine-row]")].map((row) => row.getAttribute("data-routine-row"))).toEqual(["mine"]);
    expect(host.querySelector("[data-routines-count]")?.textContent).toBe("1");
    expect(host.textContent).not.toContain("Nightly update");
    expect(host.textContent).not.toContain("레인 받은편지함");
    expect(onRoutineCount).toHaveBeenLastCalledWith(1);
  });

  it("reports zero and explains the empty state when only other threads have routines", async () => {
    setWebLocaleForTest("en");
    const onRoutineCount = vi.fn();
    const others = hostRoutines().filter((r) => r.boundThreadId !== BOT);
    const store = fakeStore(() => Promise.resolve({ ok: true, routines: others }));
    const { host } = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn(), onRoutineCount });
    await flush();
    expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(0);
    expect(host.querySelector("[data-routines-count]")?.textContent).toBe("");
    expect(host.querySelector("[data-routines-empty]")?.textContent).toBe("No routines yet.");
    expect(onRoutineCount).toHaveBeenLastCalledWith(0);
  });

  it("shows none for a bot that has no chat yet", async () => {
    setWebLocaleForTest("en");
    const onRoutineCount = vi.fn();
    const store = fakeStore(() => Promise.resolve({ ok: true, routines: hostRoutines() }));
    const { host } = render({ store, botThreadId: null, connection: "open", now: NOW, onOpenRoutines: vi.fn(), onRoutineCount });
    await flush();
    expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(0);
    expect(onRoutineCount).toHaveBeenLastCalledWith(0);
  });

  it("follows a bot switch: its rows, its count, and Show more starts collapsed again", async () => {
    setWebLocaleForTest("en");
    const onRoutineCount = vi.fn();
    const many = Array.from({ length: 7 }, (_, i) => routine(`a${i}`, { boundThreadId: BOT }));
    const store = fakeStore(() => Promise.resolve({ ok: true, routines: [...many, routine("b1", { title: "Other bot digest", boundThreadId: "t-other-bot" })] }));
    const { host, rerender } = render({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn(), onRoutineCount });
    await flush();
    act(() => host.querySelector<HTMLButtonElement>("button[data-routines-more]")?.click());
    expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(7);

    rerender({ store, botThreadId: "t-other-bot", connection: "open", now: NOW, onOpenRoutines: vi.fn(), onRoutineCount });
    // The other bot's rows show at once, never this bot's.
    expect([...host.querySelectorAll("[data-routine-row]")].map((row) => row.getAttribute("data-routine-row"))).toEqual(["b1"]);
    await flush();
    expect(host.querySelector("[data-routines-count]")?.textContent).toBe("1");
    expect(onRoutineCount).toHaveBeenLastCalledWith(1);
    expect(host.querySelector("button[data-routines-more]")).toBeNull();

    rerender({ store, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn(), onRoutineCount });
    await flush();
    expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(BOT_ROUTINES_ROW_LIMIT);
    expect(host.querySelector("button[data-routines-more]")?.getAttribute("aria-expanded")).toBe("false");
    expect(onRoutineCount).toHaveBeenLastCalledWith(7);
  });
});
