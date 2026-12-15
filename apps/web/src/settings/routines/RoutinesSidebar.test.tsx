// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RoutinesMode } from "./RoutinesMode.tsx";
import type {
  CreateRoutineInput,
  RoutineBotOption,
  RoutineEntry,
  RoutinesListResult,
  RoutinesMutationResult,
  RoutinesStorePort,
  UpdateRoutineInput,
} from "./types.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function setNativeValue(element: HTMLInputElement | HTMLTextAreaElement, value: string): void {
  const proto =
    element instanceof HTMLTextAreaElement
      ? HTMLTextAreaElement.prototype
      : HTMLInputElement.prototype;
  const descriptor = Object.getOwnPropertyDescriptor(proto, "value");
  descriptor?.set?.call(element, value);
  element.dispatchEvent(new Event("input", { bubbles: true }));
  element.dispatchEvent(new Event("change", { bubbles: true }));
}

async function flushMicrotasks(): Promise<void> {
  await act(async () => {
    for (let i = 0; i < 6; i += 1) {
      await Promise.resolve();
    }
  });
}

function makeRoutine(
  overrides: Partial<RoutineEntry> & { readonly id: string; readonly title: string },
): RoutineEntry {
  return {
    prompt: "Check build health and summarize blockers.",
    enabled: true,
    schedule: { type: "interval", everyMs: 30 * 60_000 },
    nextRunAt: "2026-12-01T13:00:00.000Z",
    lastRunAt: "2026-12-01T12:30:00.000Z",
    lastRunStatus: "succeeded",
    lastRunError: null,
    lastRunThreadId: null,
    notificationPolicy: "important_updates",
    projectTitle: "Core workspace",
    createdBy: "user",
    createdByThreadId: null,
    createdByThreadTitle: null,
    createdAt: "2026-12-01T08:00:00.000Z",
    boundThreadId: null,
    ...overrides,
  };
}

function makeMemoryStore(
  initial: readonly RoutineEntry[],
  overrides?: Partial<RoutinesStorePort>,
) {
  let routines = [...initial];
  const listSpy = vi.fn(async (): Promise<RoutinesListResult> => ({
    ok: true,
    routines: [...routines],
  }));
  const createSpy = vi.fn(
    async (input: CreateRoutineInput): Promise<RoutinesMutationResult<RoutineEntry>> => {
      const created: RoutineEntry = {
        id: `rt-${routines.length + 1}`,
        title: input.title,
        prompt: input.prompt,
        enabled: input.enabled,
        schedule: input.schedule,
        nextRunAt: input.schedule.type === "webhook" ? null : "2026-12-02T09:00:00.000Z",
        lastRunAt: null,
        lastRunStatus: "never",
        lastRunError: null,
        lastRunThreadId: null,
        notificationPolicy: input.notificationPolicy,
        projectTitle: input.projectTitle ?? null,
        createdBy: "user",
        createdByThreadId: null,
        createdByThreadTitle: null,
        createdAt: "2026-12-01T12:00:00.000Z",
        boundThreadId: input.boundThreadId ?? null,
      };
      routines = [created, ...routines];
      return { ok: true, routine: created };
    },
  );
  const updateSpy = vi.fn(
    async (id: string, input: UpdateRoutineInput): Promise<RoutinesMutationResult<RoutineEntry>> => {
      const existing = routines.find((item) => item.id === id);
      if (!existing) return { ok: false, message: "Not found" };
      const updated: RoutineEntry = {
        ...existing,
        ...(input.boundThreadId !== undefined ? { boundThreadId: input.boundThreadId } : {}),
        ...(input.notificationPolicy ? { notificationPolicy: input.notificationPolicy } : {}),
      };
      routines = routines.map((item) => (item.id === id ? updated : item));
      return { ok: true, routine: updated };
    },
  );
  const toggleSpy = vi.fn(
    async (id: string, enabled: boolean): Promise<RoutinesMutationResult<RoutineEntry>> => {
      const existing = routines.find((item) => item.id === id);
      if (!existing) return { ok: false, message: "Not found" };
      const updated: RoutineEntry = { ...existing, enabled };
      routines = routines.map((item) => (item.id === id ? updated : item));
      return { ok: true, routine: updated };
    },
  );
  const runNowSpy = vi.fn(async (id: string): Promise<RoutinesMutationResult<RoutineEntry>> => {
    const existing = routines.find((item) => item.id === id);
    if (!existing) return { ok: false, message: "Not found" };
    const updated: RoutineEntry = { ...existing, lastRunStatus: "running" };
    routines = routines.map((item) => (item.id === id ? updated : item));
    return { ok: true, routine: updated };
  });
  const deleteSpy = vi.fn(async (id: string): Promise<RoutinesMutationResult> => {
    routines = routines.filter((item) => item.id !== id);
    return { ok: true };
  });

  const store: RoutinesStorePort = {
    listRoutines: overrides?.listRoutines ?? listSpy,
    createRoutine: overrides?.createRoutine ?? createSpy,
    updateRoutine: overrides?.updateRoutine ?? updateSpy,
    setRoutineEnabled: overrides?.setRoutineEnabled ?? toggleSpy,
    runRoutineNow: overrides?.runRoutineNow ?? runNowSpy,
    deleteRoutine: overrides?.deleteRoutine ?? deleteSpy,
  };
  return { store, listSpy, createSpy, toggleSpy, runNowSpy, deleteSpy };
}

async function mountRoutinesMode(
  store: RoutinesStorePort,
  bots: readonly RoutineBotOption[] = [{ botId: "main", name: "GOAT", threadId: "t-main" }],
): Promise<{ readonly container: HTMLDivElement; readonly root: Root }> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(
      <RoutinesMode
        top={<div data-test-top="" />}
        rail={<div data-test-rail="" />}
        store={store}
        bots={bots}
      />,
    );
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, root };
}

describe("RoutinesMode + RoutinesSidebar", () => {
  it("keeps one sidebar search and synchronizes status segments, selection, and + New routine", async () => {
    const { store, createSpy } = makeMemoryStore([
      makeRoutine({
        id: "r-active",
        title: "Morning digest",
        enabled: true,
        schedule: { type: "fixed_time", timeOfDay: "09:00" },
        lastRunStatus: "succeeded",
      }),
      makeRoutine({
        id: "r-paused",
        title: "Release notes sweep",
        enabled: false,
        schedule: { type: "interval", everyMs: 30 * 60_000 },
        lastRunStatus: "never",
      }),
      makeRoutine({
        id: "r-failed",
        title: "CI flake monitor",
        enabled: true,
        schedule: { type: "interval", everyMs: 15 * 60_000 },
        lastRunStatus: "failed",
        lastRunError: "Timed out waiting for runner",
      }),
    ]);

    const { container } = await mountRoutinesMode(store);
    await flushMicrotasks();

    // 3-pane Frame architecture: resizable sidebar + resize handle + floating main well.
    expect(container.querySelector("[data-resizable-sidebar]")).not.toBeNull();
    expect(container.querySelector("[data-sidebar-resize-handle]")).not.toBeNull();
    expect(container.querySelector("[data-routines-sidebar]")).not.toBeNull();
    expect(container.querySelector("[data-main-well]")).not.toBeNull();

    // The sidebar owns search and its vertical tabs. The main counts are a button group.
    expect(container.querySelectorAll('input[type="search"]').length).toBe(1);
    expect(container.querySelectorAll('[role="tablist"]').length).toBe(1);

    // Tabular counts for All / Active / Paused / Failed.
    expect(container.querySelector('[data-routines-sidebar-count="all"]')?.textContent).toBe("3");
    expect(container.querySelector('[data-routines-sidebar-count="active"]')?.textContent).toBe("2");
    expect(container.querySelector('[data-routines-sidebar-count="paused"]')?.textContent).toBe("1");
    expect(container.querySelector('[data-routines-sidebar-count="failed"]')?.textContent).toBe("1");

    expect(container.querySelector('[data-routines-sidebar-filter="active"]')?.getAttribute("aria-selected")).toBe("true");
    expect(container.querySelectorAll("[data-routine-row]")).toHaveLength(2);
    expect(container.querySelector('[data-routine-sidebar-item="r-paused"]')).toBeNull();
    await act(async () => container.querySelector<HTMLButtonElement>('[data-routine-filter="all"]')!.click());
    expect(container.querySelectorAll("[data-routine-row]")).toHaveLength(3);

    // Routine rows show status dots, cadence, and ON/OFF state.
    const activeItem = container.querySelector<HTMLButtonElement>('[data-routine-sidebar-item="r-active"]');
    const pausedItem = container.querySelector<HTMLButtonElement>('[data-routine-sidebar-item="r-paused"]');
    const failedItem = container.querySelector<HTMLButtonElement>('[data-routine-sidebar-item="r-failed"]');
    expect(activeItem?.textContent).toContain("Morning digest");
    expect(activeItem?.textContent).toContain("Daily at 09:00");
    expect(activeItem?.querySelector('[data-routine-enabled="on"]')).not.toBeNull();
    expect(pausedItem?.querySelector('[data-routine-enabled="off"]')).not.toBeNull();
    expect(failedItem?.querySelector('[data-routine-status-dot="failed"]')).not.toBeNull();

    // Status filter: Failed shows only CI flake monitor in both sidebar and main well.
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-routines-sidebar-filter="failed"]')?.click();
    });
    expect(container.querySelectorAll("[data-routine-sidebar-item]").length).toBe(1);
    expect(container.querySelector('[data-routine-sidebar-item="r-failed"]')).not.toBeNull();
    expect(container.querySelectorAll("[data-routine-row]").length).toBe(1);
    expect(container.querySelector('[data-routine-row="r-failed"]')).not.toBeNull();

    // Status filter: Paused shows only Release notes sweep.
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-routines-sidebar-filter="paused"]')?.click();
    });
    expect(container.querySelectorAll("[data-routine-sidebar-item]").length).toBe(1);
    expect(container.querySelector('[data-routine-row="r-paused"]')).not.toBeNull();

    // Status filter: Active shows 2 routines.
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-routines-sidebar-filter="active"]')?.click();
    });
    expect(container.querySelectorAll("[data-routine-sidebar-item]").length).toBe(2);

    // Back to All, then search narrows both sidebar and main well.
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-routines-sidebar-filter="all"]')?.click();
    });
    const searchInput = container.querySelector<HTMLInputElement>("[data-routines-sidebar-search]");
    expect(searchInput).not.toBeNull();
    await act(async () => {
      setNativeValue(searchInput!, "digest");
    });
    expect(container.querySelectorAll("[data-routine-sidebar-item]").length).toBe(1);
    expect(container.querySelector('[data-routine-row="r-active"]')).not.toBeNull();
    expect(container.querySelector('[data-routine-row="r-failed"]')).toBeNull();

    // Filtered empty state + Clear filters button works.
    await act(async () => {
      setNativeValue(searchInput!, "nonexistent-xyz");
    });
    expect(container.querySelector("[data-routines-sidebar-filtered-empty]")).not.toBeNull();
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-routines-sidebar-clear-filters]")?.click();
    });
    expect(container.querySelectorAll("[data-routine-sidebar-item]").length).toBe(3);

    // Selecting a routine focuses its detail card in the main floating well; All routines returns.
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-routine-sidebar-item="r-failed"]')?.click();
    });
    expect(
      container.querySelector('[data-routine-sidebar-item="r-failed"]')?.getAttribute("data-selected"),
    ).toBe("true");
    expect(container.querySelector('[data-routines-detail-view="r-failed"]')).not.toBeNull();
    expect(container.querySelectorAll("[data-routine-row]").length).toBe(1);

    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-routines-back-to-all]")?.click();
    });
    expect(container.querySelectorAll("[data-routine-row]").length).toBe(3);

    await act(async () => container.querySelector<HTMLButtonElement>('[data-routines-sidebar-filter="paused"]')!.click());
    expect(container.querySelectorAll("[data-routine-row]")).toHaveLength(1);

    // Clicking '+' in RoutinesSidebar opens the create panel in the main floating well.
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-routines-sidebar-new]")?.click();
    });
    const titleInput = container.querySelector<HTMLInputElement>('form input[name="routineTitle"]');
    const promptInput = container.querySelector<HTMLTextAreaElement>('form textarea[name="routinePrompt"]');
    expect(titleInput).not.toBeNull();
    expect(promptInput).not.toBeNull();

    await act(async () => {
      setNativeValue(titleInput!, "Nightly triage");
      setNativeValue(promptInput!, "Summarize open issues and failed checks.");
    });
    await act(async () => {
      container.querySelector<HTMLFormElement>("form")?.dispatchEvent(
        new Event("submit", { bubbles: true, cancelable: true }),
      );
    });
    await flushMicrotasks();

    expect(createSpy).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[data-routines-sidebar-count="all"]')?.textContent).toBe("4");
    expect(container.querySelector('[data-routine-sidebar-item="rt-4"]')?.getAttribute("data-selected")).toBe("true");
    expect(container.querySelector('[data-routines-detail-view="rt-4"]')).not.toBeNull();
  });

  it("renders honest loading, error+retry, and empty states in RoutinesSidebar (UX-STATE-01)", async () => {
    let resolveFirst!: (value: RoutinesListResult) => void;
    let attempt = 0;
    const listRoutines = vi.fn((): Promise<RoutinesListResult> => {
      attempt += 1;
      if (attempt === 1) {
        return new Promise<RoutinesListResult>((resolve) => {
          resolveFirst = resolve;
        });
      }
      return Promise.resolve({ ok: true, routines: [] });
    });

    const { store } = makeMemoryStore([], { listRoutines });
    const { container } = await mountRoutinesMode(store);

    // Loading skeleton shown while initial request is pending.
    expect(container.querySelector("[data-routines-sidebar-loading]")).not.toBeNull();
    expect(
      container.querySelector<HTMLButtonElement>("[data-routines-sidebar-new]")?.disabled,
    ).toBe(true);

    // Error state exposes Retry button in sidebar.
    await act(async () => {
      resolveFirst({ ok: false, kind: "error", message: "Scheduler offline" });
    });
    await flushMicrotasks();
    expect(container.querySelector("[data-routines-sidebar-error]")?.textContent).toContain(
      "Scheduler offline",
    );

    // Clicking Retry recovers into honest empty state with create action.
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-routines-sidebar-retry]")?.click();
    });
    await flushMicrotasks();
    expect(container.querySelector("[data-routines-sidebar-empty]")).not.toBeNull();
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-routines-sidebar-empty-create]")?.click();
    });
    expect(container.querySelector('form input[name="routineTitle"]')).not.toBeNull();
  });
});
