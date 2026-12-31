// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostProvider } from "../../host/HostProvider.tsx";
import { HostClient } from "../../host/client.ts";
import { OfflineTransport } from "../../host/transport.ts";
import { memoryStorage } from "../../host/outbox.ts";
import { RoutineCreatePanel } from "../../settings/routines/RoutineCreatePanel.tsx";
import { V1I18n } from "../../i18n.tsx";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import type { RoutineEntry, RoutinesListResult, RoutinesMutationResult, RoutinesStorePort } from "../../settings/routines/types.ts";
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

type RoutineOptions = Partial<Omit<BotOverviewRoutinesProps, "store">>;

function render(store: RoutinesStorePort, { locale = "en", ...props }: RoutineOptions & { locale?: "en" | "ko" } = {}) {
  setWebLocaleForTest(locale);
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const rerender = (next: Partial<BotOverviewRoutinesProps> = {}) => {
    const defaults: BotOverviewRoutinesProps = {
      store, RoutineEdit: RoutineCreatePanel, botThreadId: BOT, connection: "open", now: NOW, onOpenRoutines: vi.fn(),
    };
    act(() => root.render(<V1I18n>{createElement(BotOverviewRoutines, { ...defaults, ...props, ...next })}</V1I18n>));
  };
  rerender();
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return { host, rerender };
}

async function show(...args: Parameters<typeof render>) {
  const view = render(...args);
  await flush();
  return view;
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

function oneTimeRoutine() {
  return {
    enabled: false, runCount: 1, lastRunStatus: "succeeded", lastRunAt: "2026-12-03T09:00:05Z",
    expiresAt: "2026-12-03T10:00:00Z", schedule: { type: "fixed_time", timeOfDay: "09:00" },
  } as const;
}

function singleRoutine(patch: Partial<RoutineEntry> = {}) {
  return async (): Promise<RoutinesListResult> => ({ ok: true, routines: [routine("r1", patch)] });
}

function fakeStore(
  list: () => Promise<RoutinesListResult>,
  toggle?: (id: string, enabled: boolean) => Promise<RoutinesMutationResult<RoutineEntry>>,
) {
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
  it("lists two routines with a schedule switch and last-run text, and Show more reveals the rest", async () => {
    const routines = [
      routine("r1", { lastRunStatus: "succeeded", lastRunAt: "2026-12-04T09:30:00Z" }),
      routine("r2", { lastRunStatus: "failed", lastRunAt: "2026-12-03T09:30:00Z" }),
      routine("r3", { enabled: false }),
      ...["r4", "r5", "r6", "r7"].map((id) => routine(id)),
    ];
    const { host } = await show(fakeStore(async () => ({ ok: true, routines })));
    expect(BOT_ROUTINES_ROW_LIMIT).toBe(2);
    expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(2);
    expect(host.querySelector("[data-routines-count]")?.textContent).toBe("7");
    const sw = switches(host);
    expect(sw.map((s) => s.getAttribute("aria-checked"))).toEqual(["true", "true"]);
    expect(sw[0]?.getAttribute("aria-label")).toBe("Run Routine r1 on schedule");
    const status = (id: string) => host.querySelector(`[data-routine-row="${id}"] [data-routine-status]`)?.textContent ?? "";
    expect(status("r1")).toContain("Last run succeeded");
    expect(status("r2")).toContain("Last run failed");
    expect(status("r1")).toContain("Every hour");
    expect(host.querySelector('[data-routine-row="r1"] [data-routine-glyph]')?.getAttribute("data-routine-glyph")).toBe("succeeded");
    expect(host.querySelector('[data-routine-row="r2"] [data-routine-glyph]')?.getAttribute("data-routine-glyph")).toBe("failed");

    const more = host.querySelector<HTMLButtonElement>("button[data-routines-more]");
    expect(more?.textContent).toBe("Show 5 more");
    expect(more?.getAttribute("aria-expanded")).toBe("false");
    act(() => more?.click());
    expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(7);
    expect(switches(host).map((s) => s.getAttribute("aria-checked"))).toEqual(["true", "true", "false", "true", "true", "true", "true"]);
    expect(status("r3")).toContain("Paused");
    expect(status("r4")).toContain("Not run yet");
    expect(more?.textContent).toBe("Show less");
    expect(more?.getAttribute("aria-expanded")).toBe("true");
  });

  it("folds a completed one-time routine under a count that opens and closes it, and leaves every other in view", async () => {
    const once = oneTimeRoutine();
    const routines = [routine("done", once), routine("failed", { ...once, lastRunStatus: "failed" }), routine("live")];
    const { host } = await show(fakeStore(async () => ({ ok: true, routines, timeZone: "UTC" })));
    const rows = () => [...host.querySelectorAll<HTMLElement>("[data-routine-row]")].map((r) => r.dataset.routineRow);
    const toggle = host.querySelector<HTMLButtonElement>("[data-routines-completed]");
    expect(rows()).toEqual(["failed", "live"]);
    expect(toggle?.textContent).toBe("Completed (1)");
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");
    act(() => toggle?.click());
    expect(rows()).toEqual(["failed", "live", "done"]);
    expect(toggle?.getAttribute("aria-expanded")).toBe("true");
    act(() => toggle?.click());
    expect(rows()).toEqual(["failed", "live"]);
  });

  it("says when a routine that has not run yet starts, until that time comes", async () => {
    const starts = { startsAt: "2027-01-18T12:00:00Z", schedule: { type: "fixed_time", timeOfDay: "12:30", weekdays: [1] } } as const;
    const routines = [routine("ahead", starts), routine("begun", { startsAt: "2026-01-18T12:00:00Z" }), routine("paused", { ...starts, enabled: false })];
    const { host } = await show(fakeStore(async () => ({ ok: true, routines })));
    act(() => host.querySelector<HTMLButtonElement>("button[data-routines-more]")?.click());
    const status = (id: string) => host.querySelector(`[data-routine-row="${id}"] [data-routine-status]`)?.textContent;
    expect(status("ahead")).toContain("Starts Jan 18");
    expect(status("begun")).toContain("Not run yet");
    expect(status("paused")).toContain("Paused · Not run yet");
  });

  it("folds nothing while the host's time zone is unknown", async () => {
    const once = routine("done", oneTimeRoutine());
    const { host } = await show(fakeStore(async () => ({ ok: true, routines: [once] })));
    expect(host.querySelector("[data-routines-completed]")).toBeNull();
    expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(1);
  });

  it("edits the bot’s existing routine without changing the owner", async () => {
    let saved = routine("r1");
    const updateRoutine = vi.fn(async () => {
      saved = { ...saved, title: "Review" };
      return { ok: true as const, routine: saved };
    });
    const store = fakeStore(async () => ({ ok: true, routines: [saved], timeZone: "UTC" }));
    const { host, rerender } = await show({ ...store, updateRoutine });
    const button = host.querySelector<HTMLButtonElement>('[data-routine-row] button[aria-haspopup="dialog"]');
    expect(button).toBeTruthy();
    await act(async () => button!.click());
    const input = document.querySelector<HTMLInputElement>('[role="dialog"] input[name="routineTitle"]')!;
    expect(input.value).toBe("Routine r1");
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "Review");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    rerender({ connection: "offline" });
    await act(async () => input.form!.requestSubmit());
    expect(updateRoutine).not.toHaveBeenCalled();
    store.listRoutines.mockResolvedValueOnce({ ok: false, kind: "error", message: "Reload failed" });
    rerender({ connection: "open" });
    await flush();
    expect(input.isConnected).toBe(true);
    await act(async () => input.form!.requestSubmit());
    expect(updateRoutine).not.toHaveBeenCalled();
    store.listRoutines.mockResolvedValueOnce({ ok: true, routines: [routine("r1", oneTimeRoutine())], timeZone: "UTC" });
    const retry = [...input.form!.querySelectorAll("button")].find((b) => b.textContent === "Try again");
    await act(async () => retry!.click());
    expect(host.querySelector("[data-routines-completed]")).not.toBeNull();
    expect(input.isConnected).toBe(true);
    expect(input.value).toBe("Review");
    await act(async () => input.form!.requestSubmit());
    expect(updateRoutine).toHaveBeenCalledWith("r1", { title: "Review" });
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(switches(host)[0]?.getAttribute("aria-label")).toBe("Run Review on schedule");
  });

  it("restores a draft after the inspector remounts on reconnect and forgets it on cancel", async () => {
    const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
    const root = createRoot(document.body.appendChild(document.createElement("div")));
    cleanup = () => { act(() => root.unmount()); client.close(); };
    const store = fakeStore(singleRoutine());
    const showCard = async (key: string) => act(async () => root.render(
      <HostProvider value={{ client, now: NOW, desktop: false, build: null }}>
        <V1I18n><BotOverviewRoutines key={key} store={store} RoutineEdit={RoutineCreatePanel} botThreadId={BOT} connection="open" now={NOW} onOpenRoutines={vi.fn()} /></V1I18n>
      </HostProvider>,
    ));
    const input = () => document.querySelector<HTMLInputElement>('[role="dialog"] input[name="intervalMinutes"]');
    await showCard("connected");
    await act(async () => document.querySelector<HTMLButtonElement>('[aria-haspopup="dialog"]')!.click());
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input(), "45");
      input()!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await showCard("reconnected");
    expect(input()?.value).toBe("45");
    await act(async () => [...input()!.form!.querySelectorAll("button")].find((b) => b.textContent === "Cancel")!.click());
    await showCard("remounted");
    expect(input()).toBeNull();
    expect(store.updateRoutine).not.toHaveBeenCalled();
  });

  it("sends the enable command from the switch and shows the host's answer", async () => {
    const toggle = Promise.withResolvers<RoutinesMutationResult<RoutineEntry>>();
    const store = fakeStore(singleRoutine(), () => toggle.promise);
    const { host } = await show(store);
    const sw = switches(host)[0];
    act(() => sw?.click());
    expect(store.setRoutineEnabled).toHaveBeenCalledWith("r1", false);
    expect(sw?.disabled).toBe(true);
    expect(sw?.getAttribute("aria-busy")).toBe("true");
    await act(async () => {
      toggle.resolve({ ok: true, routine: routine("r1", { enabled: false }) });
      await Promise.resolve();
    });
    expect(switches(host)[0]?.getAttribute("aria-checked")).toBe("false");
    expect(switches(host)[0]?.disabled).toBe(false);
    expect(host.querySelector('[data-routine-row="r1"] [data-routine-status]')?.textContent).toContain("Paused");
  });

  it("keeps the old state and says why when the host refuses the toggle", async () => {
    const store = fakeStore(singleRoutine(), async () => ({ ok: false, message: "scheduler busy" }));
    const { host } = await show(store);
    act(() => switches(host)[0]?.click());
    await flush();
    expect(switches(host)[0]?.getAttribute("aria-checked")).toBe("true");
    expect(host.querySelector('[data-routine-row="r1"] [role="alert"]')?.textContent).toBe("Couldn't update Routine r1: scheduler busy");
  });

  it("shows a skeleton while loading, never the empty state", () => {
    const store = fakeStore(() => new Promise(() => {}));
    const { host } = render(store);
    const loading = host.querySelector('[data-routines-loading][role="status"]');
    expect(loading?.getAttribute("aria-label")).toBe("Loading routines");
    expect(loading?.getAttribute("aria-busy")).toBe("true");
    expect(host.querySelector("[data-routines-empty]")).toBeNull();
  });

  it("renders one New routine link and no section when there are no routines", async () => {
    const onOpenRoutines = vi.fn();
    const { host } = await show(fakeStore(async () => ({ ok: true, routines: [] })), { onOpenRoutines });
    expect(host.querySelector("h3, .bh-group-card")).toBeNull();
    expect(host.querySelectorAll("button")).toHaveLength(1);
    const create = host.querySelector<HTMLButtonElement>("button[data-routines-new]");
    expect(create?.textContent).toBe("New routine");
    expect(create?.getAttribute("aria-label")).toBe("New routine, opens Routines");
    expect(create?.hasAttribute("title")).toBe(false);
    act(() => create?.click());
    expect(onOpenRoutines).toHaveBeenCalledTimes(1);
  });

  it("shows an alert with Retry on a load error, and Retry loads again", async () => {
    const store = fakeStore(singleRoutine());
    store.listRoutines.mockResolvedValueOnce({ ok: false, kind: "error", message: "boom" });
    const { host } = await show(store);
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
    const store = fakeStore(singleRoutine());
    const offline = render(store, { connection: "offline" });
    expect(store.listRoutines).not.toHaveBeenCalled();
    expect(offline.host.querySelector('[data-routines-offline][role="status"]')?.textContent).toBe(
      "Can't reach your host. Routines show here when it reconnects.",
    );
    cleanup?.();
    cleanup = null;

    const live = await show(store);
    live.rerender({ connection: "offline" });
    expect(live.host.querySelector('[data-routines-offline][role="status"]')?.textContent).toBe("Offline · showing saved routines");
    expect(live.host.querySelectorAll("[data-routine-row]")).toHaveLength(1);
    expect(switches(live.host)[0]?.disabled).toBe(true);
    live.rerender();
    await flush();
    expect(store.listRoutines).toHaveBeenCalledTimes(2);
    expect(switches(live.host)[0]?.disabled).toBe(false);
  });

  it("says in one line, without a section, when the host does not support routines", async () => {
    const { host } = await show(fakeStore(async () => ({ ok: false, kind: "unavailable" })));
    expect(host.querySelector('[data-routines-unavailable][role="status"]')?.textContent).toBe("This host doesn't support routines.");
    expect(host.querySelector("[data-routines-empty], h3, button")).toBeNull();
  });

  it("spins a running routine's glyph only while it is visible", async () => {
    const { host } = await show(fakeStore(singleRoutine({ lastRunStatus: "running" })));
    const glyph = host.querySelector<HTMLElement>('[data-routine-row="r1"] [data-routine-glyph="running"]');
    expect(glyph?.classList.contains("goat2-visible-animate-spin")).toBe(true);
    expect(glyph?.style.getPropertyValue("--visible-animation-state")).toBe("paused");
    expect(host.querySelector('[data-routine-row="r1"] [data-routine-status]')?.textContent).toContain("Running now");
  });

  it("localizes in Korean", async () => {
    const { host } = await show(fakeStore(singleRoutine({ enabled: false })), { locale: "ko" });
    expect(host.querySelector('[data-routine-row="r1"] [data-routine-status]')?.textContent).toContain("일시정지");
    expect(switches(host)[0]?.getAttribute("aria-label")).toBe("Routine r1 예약 실행");
  });
});

describe("BotOverviewRoutines across stores and over time", () => {
  async function advanceRefresh() {
    await act(async () => {
      vi.advanceTimersByTime(BOT_ROUTINES_REFRESH_MS);
      await Promise.resolve();
    });
    await flush();
  }

  it("drops another store's rows, switches and late answers when the store changes", async () => {
    const oldToggle = Promise.withResolvers<RoutinesMutationResult<RoutineEntry>>();
    const oldStore = fakeStore(singleRoutine({ title: "Old host routine" }), () => oldToggle.promise);
    const newList = Promise.withResolvers<RoutinesListResult>();
    const newStore = fakeStore(() => newList.promise);
    const { host, rerender } = await show(oldStore);
    act(() => switches(host)[0]?.click());
    expect(oldStore.setRoutineEnabled).toHaveBeenCalledWith("r1", false);

    rerender({ store: newStore });
    // Nothing of the old host is left to click while the new one loads.
    expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(0);
    expect(switches(host)).toHaveLength(0);
    expect(host.querySelector("[data-routines-loading]")).not.toBeNull();

    await act(async () => {
      oldToggle.resolve({ ok: true, routine: routine("r1", { title: "Old host routine", enabled: false }) });
      newList.resolve({ ok: true, routines: [routine("r1", { title: "New host routine" })] });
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
      const store = fakeStore(singleRoutine({ lastRunStatus: "succeeded" }));
      store.listRoutines.mockResolvedValueOnce({ ok: true, routines: [routine("r1", { lastRunStatus: "running" })] });
      const { host } = await show(store);
      expect(store.listRoutines).toHaveBeenCalledTimes(1);
      expect(host.querySelector('[data-routine-row="r1"] [data-routine-status]')?.textContent).toContain("Running now");

      await advanceRefresh();
      expect(store.listRoutines).toHaveBeenCalledTimes(2);
      expect(host.querySelector('[data-routine-row="r1"] [data-routine-status]')?.textContent).toContain("Last run succeeded");

      visibility = "hidden";
      await act(async () => {
        // A browser fires visibilitychange whenever visibilityState changes; the poll's timer stops on it (idleTimers 0).
        document.dispatchEvent(new Event("visibilitychange"));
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
      const store = fakeStore(async () => ({ ok: false, kind: "error", message: "blip" }));
      store.listRoutines.mockResolvedValueOnce({ ok: true, routines: [routine("r1")] });
      const { host } = await show(store);
      await advanceRefresh();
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

  const hostStore = () => fakeStore(async () => ({ ok: true, routines: hostRoutines() }));

  it("shows only routines bound to this bot's chat and reports only their count", async () => {
    const onRoutineCount = vi.fn();
    const { host } = await show(hostStore(), { onRoutineCount });
    expect([...host.querySelectorAll("[data-routine-row]")].map((row) => row.getAttribute("data-routine-row"))).toEqual(["mine"]);
    expect(host.querySelector("[data-routines-count]")?.textContent).toBe("1");
    expect(host.textContent).not.toContain("Nightly update");
    expect(host.textContent).not.toContain("레인 받은편지함");
    expect(onRoutineCount).toHaveBeenLastCalledWith(1);
  });

  it("reports zero and offers a new routine when only other threads have routines", async () => {
    const onRoutineCount = vi.fn();
    const others = hostRoutines().filter((r) => r.boundThreadId !== BOT);
    const { host } = await show(fakeStore(async () => ({ ok: true, routines: others })), { onRoutineCount });
    expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(0);
    expect(host.querySelector("[data-routines-empty]")?.textContent).toBe("New routine");
    expect(onRoutineCount).toHaveBeenLastCalledWith(0);
  });

  it("shows none for a bot that has no chat yet", async () => {
    const onRoutineCount = vi.fn();
    const { host } = await show(hostStore(), { botThreadId: null, onRoutineCount });
    expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(0);
    expect(onRoutineCount).toHaveBeenLastCalledWith(0);
  });

  it("follows a bot switch: its rows, its count, and Show more starts collapsed again", async () => {
    const onRoutineCount = vi.fn();
    const many = Array.from({ length: 7 }, (_, i) => routine(`a${i}`, { boundThreadId: BOT }));
    const store = fakeStore(async () => ({
      ok: true, routines: [...many, routine("b1", { title: "Other bot digest", boundThreadId: "t-other-bot" })],
    }));
    const { host, rerender } = await show(store, { onRoutineCount });
    act(() => host.querySelector<HTMLButtonElement>("button[data-routines-more]")?.click());
    expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(7);

    rerender({ botThreadId: "t-other-bot" });
    // The other bot's rows show at once, never this bot's.
    expect([...host.querySelectorAll("[data-routine-row]")].map((row) => row.getAttribute("data-routine-row"))).toEqual(["b1"]);
    await flush();
    expect(host.querySelector("[data-routines-count]")?.textContent).toBe("1");
    expect(onRoutineCount).toHaveBeenLastCalledWith(1);
    expect(host.querySelector("button[data-routines-more]")).toBeNull();

    rerender();
    await flush();
    expect(host.querySelectorAll("[data-routine-row]")).toHaveLength(BOT_ROUTINES_ROW_LIMIT);
    expect(host.querySelector("button[data-routines-more]")?.getAttribute("aria-expanded")).toBe("false");
    expect(onRoutineCount).toHaveBeenLastCalledWith(7);
  });
});
