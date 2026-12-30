// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import {
  RoutineCreationCard,
  RoutinesGlobalSettingsMain,
  RoutinesSettingsMain,
  RoutinesSettingsPage,
  SETTINGS_ROUTINES_PATH,
  createHostRoutinesStore,
  formatRoutineSchedule,
  validateTimeOfDay,
  type CreateRoutineInput,
  type RoutineEntry,
  type RoutinesListResult,
  type RoutinesMutationResult,
  type RoutinesStorePort,
} from "./RoutinesSettingsPage.tsx";
import { ROUTINES_GLOBAL_SETTINGS_STORAGE_KEY } from "./routines/globalSettings.ts";
import type { RoutineBotOption, UpdateRoutineInput } from "./routines/types.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  document.body.innerHTML = "";
  document.documentElement.lang = "en";
  localStorage.removeItem(ROUTINES_GLOBAL_SETTINGS_STORAGE_KEY);
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function setNativeValue(
  el: HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement,
  value: string,
): void {
  const proto =
    el instanceof HTMLTextAreaElement
      ? HTMLTextAreaElement.prototype
      : el instanceof HTMLSelectElement
        ? HTMLSelectElement.prototype
        : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value")?.set?.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
  el.dispatchEvent(new Event("change", { bubbles: true }));
}

async function flush(): Promise<void> {
  await act(async () => {
    for (let i = 0; i < 6; i += 1) await Promise.resolve();
  });
}

async function click(el: HTMLElement | null | undefined): Promise<void> {
  await act(async () => {
    el?.click();
  });
}

async function fill(
  el: HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement | null | undefined,
  value: string,
): Promise<void> {
  await act(async () => {
    if (el) setNativeValue(el, value);
  });
}

async function setDocLang(lang: string): Promise<void> {
  await act(async () => {
    document.documentElement.lang = lang;
    for (let i = 0; i < 6; i += 1) await Promise.resolve();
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

function makeMemoryStore(initial: readonly RoutineEntry[], overrides?: Partial<RoutinesStorePort>) {
  let routines = [...initial];
  const updateItem = (id: string, fn: (item: RoutineEntry) => RoutineEntry): RoutinesMutationResult<RoutineEntry> => {
    const existing = routines.find((item) => item.id === id);
    if (!existing) return { ok: false, message: "Not found" };
    const updated = fn(existing);
    routines = routines.map((item) => (item.id === id ? updated : item));
    return { ok: true, routine: updated };
  };
  const listSpy = vi.fn(async (): Promise<RoutinesListResult> => ({ ok: true, routines: [...routines] }));
  const createSpy = vi.fn(async (input: CreateRoutineInput): Promise<RoutinesMutationResult<RoutineEntry>> => {
    const created = makeRoutine({
      id: `rt-${routines.length + 1}`,
      title: input.title,
      prompt: input.prompt,
      enabled: input.enabled,
      schedule: input.schedule,
      nextRunAt: input.schedule.type === "webhook" ? null : "2026-12-02T09:00:00.000Z",
      lastRunAt: null,
      lastRunStatus: "never",
      notificationPolicy: input.notificationPolicy,
      projectTitle: input.projectTitle ?? null,
      createdAt: "2026-12-01T12:00:00.000Z",
      boundThreadId: input.boundThreadId ?? null,
    });
    routines = [created, ...routines];
    return { ok: true, routine: created };
  });
  const toggleSpy = vi.fn(async (id: string, enabled: boolean) => updateItem(id, (r) => ({ ...r, enabled })));
  const runNowSpy = vi.fn(async (id: string) => updateItem(id, (r) => ({ ...r, lastRunStatus: "running" })));
  const deleteSpy = vi.fn(async (id: string): Promise<RoutinesMutationResult> => {
    routines = routines.filter((item) => item.id !== id);
    return { ok: true };
  });
  const updateSpy = vi.fn(async (id: string, input: UpdateRoutineInput) =>
    updateItem(id, (r) => ({
      ...r,
      ...(input.boundThreadId !== undefined ? { boundThreadId: input.boundThreadId } : {}),
      ...(input.notificationPolicy ? { notificationPolicy: input.notificationPolicy } : {}),
    })),
  );
  const store: RoutinesStorePort = {
    listRoutines: overrides?.listRoutines ?? listSpy,
    createRoutine: overrides?.createRoutine ?? createSpy,
    updateRoutine: overrides?.updateRoutine ?? updateSpy,
    setRoutineEnabled: overrides?.setRoutineEnabled ?? toggleSpy,
    runRoutineNow: overrides?.runRoutineNow ?? runNowSpy,
    deleteRoutine: overrides?.deleteRoutine ?? deleteSpy,
  };
  return { store, listSpy, createSpy, toggleSpy, runNowSpy, deleteSpy, updateSpy };
}

async function mountNode(node: ReactNode): Promise<{ readonly container: HTMLDivElement; readonly root: Root }> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(node);
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, root };
}

async function renderRoutinesPage(options?: {
  readonly store?: RoutinesStorePort;
  readonly onOpenThread?: (threadId: string) => void;
  readonly bots?: readonly RoutineBotOption[];
  readonly draftBotThreadId?: string | null;
  readonly onDraftDone?: () => void;
}) {
  return mountNode(
    <RoutinesSettingsMain
      {...(options?.store ? { store: options.store } : {})}
      {...(options?.onOpenThread ? { onOpenThread: options.onOpenThread } : {})}
      {...(options?.bots ? { bots: options.bots } : {})}
      {...(options?.draftBotThreadId !== undefined ? { draftBotThreadId: options.draftBotThreadId } : {})}
      {...(options?.onDraftDone ? { onDraftDone: options.onDraftDone } : {})}
    />,
  );
}

function findButton(container: HTMLElement, label: string): HTMLButtonElement | undefined {
  return [...container.querySelectorAll<HTMLButtonElement>("button")].find(
    (btn) => btn.textContent?.trim() === label,
  );
}

const REALISTIC_HOST_STATUS = {
  type: "host_status" as const,
  subId: "h-live",
  pressure: { level: "ok" as const, since: "2026-12-01T00:00:00.000Z", reasons: [], loadPerCore: 0.25, eventLoopDelayMs: 1 },
  disk: { level: "ok" as const, since: "2026-12-01T00:00:00.000Z", availableBytes: 120_000_000_000, totalBytes: 500_000_000_000 },
  admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: 4 },
  forge: true,
  phones: { max: 5 },
};

function makeFakeHostClient(command: ReturnType<typeof vi.fn>) {
  return {
    getSnapshot: () => ({ connection: "open" as const }),
    watchHostStatus: (cb: (status: Record<string, unknown> | null) => void) => {
      cb(REALISTIC_HOST_STATUS);
      return () => {};
    },
    command,
  };
}

describe("RoutinesSettingsPage", () => {
  const BOTS: readonly RoutineBotOption[] = [
    { botId: "main", name: "GOAT", threadId: "t-main" },
    { botId: "reviewer", name: "Reviewer", threadId: "t-reviewer" },
  ];
  const botSelect = (root: ParentNode, routineId?: string) =>
    root.querySelector<HTMLSelectElement>(
      routineId
        ? `[data-routine-row="${routineId}"] select[data-routine-bot-select]`
        : "form select[data-routine-bot-select]",
    );

  it("shows a routine's start and end only when it has them", async () => {
    setWebLocaleForTest("en");
    const { store } = makeMemoryStore([
      makeRoutine({ id: "once", title: "January run", startsAt: "2027-01-18T12:00:00Z", expiresAt: "2027-01-19T12:00:00Z" }),
      makeRoutine({ id: "open", title: "Open run" }),
    ]);
    const { container } = await mountNode(<RoutinesSettingsPage store={store} />);
    await flush();
    const cells = (id: string) =>
      [...container.querySelectorAll(`[data-routine-row="${id}"] [data-routine-window]`)].map((c) => c.textContent);
    expect(cells("once")).toEqual([expect.stringMatching(/^StartJan 18/), expect.stringMatching(/^EndJan 19/)]);
    expect(cells("open")).toEqual([]);
  });

  it("starts active, recovers paused rows after a toggle, and keeps search misses distinct", async () => {
    const { store, toggleSpy } = makeMemoryStore([
      makeRoutine({ id: "a", title: "Digest", enabled: false }),
      makeRoutine({ id: "b", title: "Review", lastRunStatus: "failed" }),
    ]);
    const { container } = await renderRoutinesPage({ store });
    const rows = () => [...container.querySelectorAll("[data-routine-row]")].map((r) => r.getAttribute("data-routine-row"));
    const clickSel = (sel: string) => click(container.querySelector<HTMLButtonElement>(sel));

    expect(rows()).toEqual(["b"]);
    expect(container.querySelector('[data-routine-filter="active"]')?.textContent).toBe("Active (1)");
    await clickSel('[role="switch"]');
    expect(toggleSpy).toHaveBeenCalledWith("b", false);
    expect(rows()).toEqual([]);
    expect(container.textContent).toContain("No active routines");
    expect(container.querySelector("[data-view-paused]")?.textContent).toBe("View paused routines (2)");
    await clickSel("[data-view-paused]");
    expect(rows()).toEqual(["a", "b"]);
    await clickSel('[role="switch"]');
    expect(rows()).toEqual(["b"]);
    await clickSel('[data-routine-filter="all"]');
    expect(rows()).toEqual(["a", "b"]);
    await clickSel('[data-routine-filter="active"]');
    expect(rows()).toEqual(["a"]);
    await fill(container.querySelector<HTMLInputElement>("input[type=search]"), "Review");
    expect(rows()).toEqual([]);
    expect(container.querySelector("[data-view-paused]")).toBeNull();
    await clickSel('[data-routine-filter="paused"]');
    expect(rows()).toEqual(["b"]);
  });

  it("labels every routine with the bot that owns it and reassigns it from the row", async () => {
    const { store, updateSpy } = makeMemoryStore([
      makeRoutine({ id: "r-main", title: "Main brief", boundThreadId: "t-main" }),
      makeRoutine({ id: "r-rev", title: "Review digest", boundThreadId: "t-reviewer" }),
      makeRoutine({ id: "r-none", title: "Nightly update", boundThreadId: null, notificationPolicy: "all_runs" }),
      makeRoutine({ id: "r-code", title: "Unblock sweep", boundThreadId: "t-coding" }),
    ]);
    const { container } = await renderRoutinesPage({ store, bots: BOTS });
    await flush();
    const label = (id: string) => botSelect(container, id)?.selectedOptions[0]?.textContent;
    expect(botSelect(container, "r-main")?.value).toBe("t-main");
    expect(label("r-main")).toBe("GOAT");
    expect(label("r-rev")).toBe("Reviewer");
    expect(label("r-none")).toBe("No bot · new thread each run");
    expect(label("r-code")).toBe("Another thread");
    expect(botSelect(container, "r-main")?.getAttribute("aria-label")).toBe("Bot for Main brief");

    await fill(botSelect(container, "r-none"), "t-reviewer");
    await flush();
    expect(updateSpy).toHaveBeenLastCalledWith("r-none", { boundThreadId: "t-reviewer" });
    expect(label("r-none")).toBe("Reviewer");

    // Unbinding switches Important updates to all_runs in the same request.
    await fill(botSelect(container, "r-rev"), "");
    await flush();
    expect(updateSpy).toHaveBeenLastCalledWith("r-rev", { boundThreadId: null, notificationPolicy: "all_runs" });
    expect(label("r-rev")).toBe("No bot · new thread each run");
  });

  it("says why and keeps the owner when the host refuses a reassignment", async () => {
    const updateRoutine = vi.fn(async (): Promise<RoutinesMutationResult<RoutineEntry>> => ({
      ok: false,
      message: "boundThreadId belongs to a different project than the scheduled task",
    }));
    const { store } = makeMemoryStore([makeRoutine({ id: "r1", title: "Digest", boundThreadId: "t-main" })], { updateRoutine });
    const { container } = await renderRoutinesPage({ store, bots: BOTS });
    await flush();
    await fill(botSelect(container, "r1"), "t-reviewer");
    await flush();
    expect(botSelect(container, "r1")?.value).toBe("t-main");
    expect(container.querySelector('[data-routine-row="r1"] [role="alert"]')?.textContent).toContain("different project");
  });

  it("new routine form picks a bot; with no bot it does not offer Important updates", async () => {
    const { store, createSpy } = makeMemoryStore([]);
    const { container } = await renderRoutinesPage({ store, bots: BOTS });
    await flush();
    await click(findButton(container, "Create routine"));

    const select = botSelect(container)!;
    const policy = container.querySelector<HTMLSelectElement>('select[name="notificationPolicy"]')!;
    expect([...select.options].map((o) => o.textContent)).toEqual(["GOAT", "Reviewer", "No bot · new thread each run"]);
    expect(select.value).toBe("");
    expect([...policy.options].map((o) => o.value)).toEqual(["all_runs", "failed_runs_only"]);
    expect(policy.value).toBe("all_runs");

    await fill(select, "t-reviewer");
    expect([...policy.options].map((o) => o.value)).toEqual(["important_updates", "all_runs", "failed_runs_only"]);
    await fill(container.querySelector<HTMLInputElement>('input[name="routineTitle"]'), "Review digest");
    await fill(container.querySelector<HTMLTextAreaElement>('textarea[name="routinePrompt"]'), "Summarize open reviews");
    await click(container.querySelector<HTMLButtonElement>('button[type="submit"]'));
    await flush();
    expect(createSpy).toHaveBeenCalledWith(expect.objectContaining({ title: "Review digest", boundThreadId: "t-reviewer" }));
    expect(botSelect(container, "rt-1")?.value).toBe("t-reviewer");
  });

  it("opens the new routine form bound to the bot it was opened from, and reports the draft used", async () => {
    const onDraftDone = vi.fn();
    const { store, createSpy } = makeMemoryStore([]);
    const { container } = await renderRoutinesPage({ store, bots: BOTS, draftBotThreadId: "t-reviewer", onDraftDone });
    await flush();
    expect(botSelect(container)?.value).toBe("t-reviewer");
    expect(container.querySelector<HTMLSelectElement>('select[name="notificationPolicy"]')?.value).toBe("important_updates");

    await fill(container.querySelector<HTMLInputElement>('input[name="routineTitle"]'), "Review digest");
    await fill(container.querySelector<HTMLTextAreaElement>('textarea[name="routinePrompt"]'), "Summarize open reviews");
    await click(container.querySelector<HTMLButtonElement>('button[type="submit"]'));
    await flush();
    expect(createSpy).toHaveBeenCalledWith(expect.objectContaining({ boundThreadId: "t-reviewer", notificationPolicy: "important_updates" }));
    expect(onDraftDone).toHaveBeenCalled();
  });

  it("opens the bound form when the draft's bot resolves after the page mounted (reload before bots load)", async () => {
    const { store } = makeMemoryStore([]);
    const { container, root } = await renderRoutinesPage({ store, bots: [] });
    await flush();
    await click(findButton(container, "Create routine"));
    expect(botSelect(container)?.value).toBe("");
    await act(async () => {
      root.render(<RoutinesSettingsMain store={store} bots={BOTS} draftBotThreadId="t-reviewer" onDraftDone={() => {}} />);
    });
    expect(botSelect(container)?.value).toBe("t-reviewer");
  });

  it("exports path constant, alias, schedule formatter, and HH:MM validator", () => {
    expect(SETTINGS_ROUTINES_PATH).toBe("/settings/routines");
    expect(RoutinesSettingsPage).toBe(RoutinesSettingsMain);
    expect(validateTimeOfDay("9:30")).toBe("09:30");
    expect(validateTimeOfDay("25:00")).toBeNull();
    expect(formatRoutineSchedule({ type: "interval", everyMs: 30 * 60_000 }, "en")).toBe("Every 30 min");
    expect(formatRoutineSchedule({ type: "interval", everyMs: 30 * 60_000 }, "ko")).toBe("30분마다");
    expect(formatRoutineSchedule({ type: "fixed_time", timeOfDay: "09:30" }, "en")).toBe("Daily at 09:30");
    expect(formatRoutineSchedule({ type: "fixed_time", timeOfDay: "09:00", weekdays: [1, 3, 5] }, "en")).toBe("Mon, Wed, Fri at 09:00");
    expect(formatRoutineSchedule({ type: "webhook" }, "ko")).toBe("웹훅");
  });

  it("renders loading skeleton, empty state with Create routine CTA, and honest disconnected error without host", async () => {
    const { container: noHostContainer } = await renderRoutinesPage();
    await flush();
    expect(noHostContainer.querySelector('[role="alert"]')?.textContent).toContain("Host not connected");

    let resolveList: ((result: RoutinesListResult) => void) | null = null;
    const { store } = makeMemoryStore([], {
      listRoutines: () => new Promise((resolve) => { resolveList = resolve; }),
    });
    const { container } = await renderRoutinesPage({ store });
    expect(container.querySelector('[role="status"]')?.textContent).toContain("Loading scheduled tasks");

    await act(async () => {
      resolveList?.({ ok: true, routines: [] });
    });
    await flush();
    expect(container.textContent).toContain("No routines scheduled yet");
    await click(findButton(container, "Create routine"));
    expect(container.querySelector('input[name="routineTitle"]')).not.toBeNull();
  });

  it("recovers from error state on Retry click", async () => {
    let calls = 0;
    const listRoutines = vi.fn(async (): Promise<RoutinesListResult> =>
      ++calls === 1
        ? { ok: false, kind: "error", message: "Schedule store busy." }
        : { ok: true, routines: [makeRoutine({ id: "r1", title: "Nightly sweep" })] },
    );
    const { store } = makeMemoryStore([], { listRoutines });
    const { container } = await renderRoutinesPage({ store });
    await flush();

    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Schedule store busy.");
    await click(findButton(container, "Try again"));
    await flush();
    expect(listRoutines).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("Nightly sweep");
  });

  it("lists interval, fixed-time, and webhook routines with status pills, agent attribution link, and controls", async () => {
    const onOpenThread = vi.fn();
    let resolveRunNow: ((result: RoutinesMutationResult<RoutineEntry>) => void) | null = null;
    const intervalRoutine = makeRoutine({
      id: "r-int",
      title: "CI pulse check",
      schedule: { type: "interval", everyMs: 30 * 60_000 },
      lastRunStatus: "succeeded",
      createdBy: "agent",
      createdByThreadId: "thread-agent-42",
      createdByThreadTitle: "Release readiness audit",
    });
    const fixedRoutine = makeRoutine({
      id: "r-fixed",
      title: "Morning digest",
      enabled: false,
      schedule: { type: "fixed_time", timeOfDay: "09:30", weekdays: [1, 3, 5] },
      lastRunStatus: "failed",
      lastRunError: "Build runner timed out after 120s.",
      lastRunThreadId: "thread-run-99",
    });
    const webhookRoutine = makeRoutine({
      id: "r-hook",
      title: "Inbound deploy hook",
      schedule: {
        type: "webhook",
        signatureSet: true,
        signatureHeader: "x-signature-256",
        webhookUrlUnavailableReason: "No public tunnel configured on this host.",
      },
      lastRunStatus: "never",
      nextRunAt: null,
      lastRunAt: null,
    });

    const runNowDeferred = vi.fn(
      (_id: string) => new Promise<RoutinesMutationResult<RoutineEntry>>((resolve) => { resolveRunNow = resolve; }),
    );
    const { store, toggleSpy, deleteSpy } = makeMemoryStore(
      [intervalRoutine, fixedRoutine, webhookRoutine],
      { runRoutineNow: runNowDeferred },
    );
    const { container } = await renderRoutinesPage({ store, onOpenThread });
    await flush();

    expect(container.querySelector('[data-routine-row="r-fixed"]')).toBeNull();
    await click(container.querySelector<HTMLButtonElement>('[data-routine-filter="all"]'));
    for (const text of [
      "Every 30 min",
      "Mon, Wed, Fri at 09:30",
      "Webhook",
      "Signature check enabled",
      "Build runner timed out after 120s.",
    ]) {
      expect(container.textContent).toContain(text);
    }

    const attribution = container.querySelector('[data-routine-attribution="r-int"]');
    expect(attribution?.textContent).toContain("Created by agent");
    expect(attribution?.textContent).toContain("Release readiness audit");
    await click(attribution?.querySelector<HTMLButtonElement>("button"));
    expect(onOpenThread).toHaveBeenCalledWith("thread-agent-42");

    await click(findButton(container, "Open run thread"));
    expect(onOpenThread).toHaveBeenCalledWith("thread-run-99");

    const toggleSwitch = container.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Enable routine CI pulse check"]',
    );
    expect(toggleSwitch?.getAttribute("aria-checked")).toBe("true");
    await click(toggleSwitch);
    await flush();
    expect(toggleSpy).toHaveBeenCalledWith("r-int", false);
    expect(toggleSwitch?.getAttribute("aria-checked")).toBe("false");

    const intRow = container.querySelector<HTMLElement>('[data-routine-row="r-int"]')!;
    const runBtn = findButton(intRow, "Run now");
    expect(runBtn).toBeDefined();
    await act(async () => {
      runBtn?.click();
      runBtn?.click();
    });
    expect(runNowDeferred).toHaveBeenCalledTimes(1);
    expect(intRow.textContent).toContain("Starting...");

    await act(async () => {
      resolveRunNow?.({ ok: true, routine: { ...intervalRoutine, enabled: false, lastRunStatus: "running" } });
    });
    await flush();
    expect(intRow.textContent).toContain("Running");

    // Delete requires inline confirmation (never window.confirm).
    const confirmSpy = vi.spyOn(window, "confirm");
    const hookRow = container.querySelector<HTMLElement>('[data-routine-row="r-hook"]')!;
    await click(findButton(hookRow, "Delete"));
    expect(hookRow.textContent).toContain('Delete "Inbound deploy hook"?');
    await click(findButton(hookRow, "Cancel"));
    expect(deleteSpy).not.toHaveBeenCalled();

    await click(findButton(hookRow, "Delete"));
    await click(findButton(hookRow, "Confirm delete"));
    await flush();
    expect(confirmSpy).not.toHaveBeenCalled();
    expect(deleteSpy).toHaveBeenCalledWith("r-hook");
    expect(container.querySelector('[data-routine-row="r-hook"]')).toBeNull();
  });

  it("validates routine creation and preserves user input when server submit fails", async () => {
    let failFirst = true;
    const createRoutine = vi.fn(async (input: CreateRoutineInput): Promise<RoutinesMutationResult<RoutineEntry>> => {
      if (failFirst) {
        failFirst = false;
        return { ok: false, message: "Routine quota reached." };
      }
      return {
        ok: true,
        routine: makeRoutine({
          id: "r-created",
          title: input.title,
          prompt: input.prompt,
          schedule: input.schedule,
          lastRunStatus: "never",
          lastRunAt: null,
        }),
      };
    });
    const { store } = makeMemoryStore([], { createRoutine });
    const { container } = await renderRoutinesPage({ store });
    await flush();
    await click(findButton(container, "Create routine"));

    const titleInput = container.querySelector<HTMLInputElement>('input[name="routineTitle"]');
    const promptInput = container.querySelector<HTMLTextAreaElement>('textarea[name="routinePrompt"]');
    const intervalInput = container.querySelector<HTMLInputElement>('input[name="intervalMinutes"]');
    const submitBtn = container.querySelector<HTMLButtonElement>('button[type="submit"]');
    expect(titleInput && promptInput && intervalInput && submitBtn).toBeTruthy();

    await fill(intervalInput, "0");
    await click(submitBtn);
    expect(container.textContent).toContain("Enter a routine title.");
    expect(container.textContent).toContain("Enter instructions for this routine.");
    expect(container.textContent).toContain("Enter an interval of at least 1 minute.");
    expect(createRoutine).not.toHaveBeenCalled();

    await click(findButton(container, "Fixed time"));
    const timeInput = container.querySelector<HTMLInputElement>('input[name="timeOfDay"]');
    await fill(titleInput, "Daily QA triage");
    await fill(promptInput, "Summarize failing checks from overnight runs.");
    await fill(timeInput, "08:45");
    await click(submitBtn);
    await flush();

    expect(container.textContent).toContain("Routine quota reached.");
    expect(titleInput?.value).toBe("Daily QA triage");
    expect(promptInput?.value).toBe("Summarize failing checks from overnight runs.");
    expect(timeInput?.value).toBe("08:45");

    await click(submitBtn);
    await flush();
    expect(container.textContent).toContain("Daily QA triage");
    expect(container.textContent).toContain("Daily at 08:45");
  });

  it("renders RoutineCreationCard for immediate timeline feedback and executes quick actions", async () => {
    const onToggleEnabled = vi.fn().mockResolvedValue(undefined);
    const onRunNow = vi.fn().mockResolvedValue(undefined);
    const onOpenSettings = vi.fn();
    const onOpenThread = vi.fn();
    const routine = makeRoutine({
      id: "r-card-1",
      title: "Hourly error scan",
      schedule: { type: "interval", everyMs: 60 * 60_000 },
      createdBy: "agent",
      createdByThreadId: "thread-origin-7",
      createdByThreadTitle: "Triage alert workflow",
    });

    const { container } = await mountNode(
      <RoutineCreationCard
        routine={routine}
        onToggleEnabled={onToggleEnabled}
        onRunNow={onRunNow}
        onOpenSettings={onOpenSettings}
        onOpenThread={onOpenThread}
      />,
    );

    for (const text of ["Routine created", "Hourly error scan", "Every hour", "Created by agent"]) {
      expect(container.textContent).toContain(text);
    }
    await click(findButton(container, "Triage alert workflow"));
    await click(findButton(container, "Pause"));
    await flush();
    await click(findButton(container, "Run now"));
    await flush();
    await click(findButton(container, "Open in Settings"));

    expect(onOpenThread).toHaveBeenCalledWith("thread-origin-7");
    expect(onToggleEnabled).toHaveBeenCalledWith("r-card-1", false);
    expect(onRunNow).toHaveBeenCalledWith("r-card-1");
    expect(onOpenSettings).toHaveBeenCalledWith("r-card-1");

    await setDocLang("ko");
    for (const text of ["루틴 생성됨", "1시간마다", "에이전트가 만듦", "설정에서 열기"]) {
      expect(container.textContent).toContain(text);
    }
  });

  it("updates RoutinesSettingsMain live between EN and KO via document.documentElement.lang", async () => {
    const { store } = makeMemoryStore([
      makeRoutine({
        id: "r-i18n",
        title: "Daily summary",
        schedule: { type: "fixed_time", timeOfDay: "09:00" },
        createdBy: "agent",
        createdByThreadId: "t-1",
        createdByThreadTitle: "Planning thread",
      }),
    ]);
    const { container } = await renderRoutinesPage({ store });
    await flush();

    for (const text of ["Scheduled tasks", "Daily at 09:00", "Created by agent"]) {
      expect(container.textContent).toContain(text);
    }
    await setDocLang("ko");
    for (const text of ["예약 작업", "매일 09:00", "에이전트가 만듦", "지금 실행", "삭제"]) {
      expect(container.textContent).toContain(text);
    }
  });

  it("maps real host bad_frame errors to unavailable and renders plain-text attribution when onOpenThread is omitted", async () => {
    const fakeClient = {
      getSnapshot: () => ({ connection: "open" as const }),
      command: vi.fn(async () => ({
        type: "command_result" as const,
        reqId: "r-bad-frame",
        ok: false as const,
        error: { code: "bad_frame", reason: "bad_frame", message: "not a valid list_scheduled_tasks frame" },
      })),
    };
    const hostStore = createHostRoutinesStore(fakeClient as never);
    const listed = await hostStore.listRoutines();
    expect(listed.ok).toBe(false);
    if (!listed.ok) expect(listed.kind).toBe("unavailable");

    const { container: unavailContainer } = await renderRoutinesPage({ store: hostStore });
    await flush();
    expect(unavailContainer.textContent).toContain("Scheduled tasks unavailable on this host");
    expect(unavailContainer.textContent).not.toContain("Could not load scheduled tasks");

    const { store } = makeMemoryStore([
      makeRoutine({
        id: "r-plain",
        title: "Nightly audit",
        createdBy: "agent",
        createdByThreadId: "thread-9",
        createdByThreadTitle: "Audit setup thread",
      }),
    ]);
    const { container } = await renderRoutinesPage({ store });
    await flush();
    const attr = container.querySelector('[data-routine-attribution="r-plain"]');
    expect(attr?.textContent).toContain("Audit setup thread");
    expect(attr?.querySelector("button")).toBeNull();
  });

  it("lists routines live against realistic host_status without scheduledTasks bit and degrades unsupported commands to unavailable", async () => {
    const liveCommand = vi.fn(async () => ({
      type: "command_result" as const,
      reqId: "r-ok",
      ok: true as const,
      value: {
        scheduledTasks: [
          {
            scheduledTaskId: "st-1",
            title: "Morning digest",
            prompt: "Summarize overnight checks",
            enabled: true,
            schedule: { type: "fixed_time", timeOfDay: "09:00" },
            notificationPolicy: "all_runs",
            createdAt: "2026-12-01T00:00:00.000Z",
          },
        ],
      },
    }));
    const okListed = await createHostRoutinesStore(makeFakeHostClient(liveCommand) as never).listRoutines();
    expect(okListed.ok).toBe(true);
    if (okListed.ok) expect(okListed.routines.map((r) => r.title)).toEqual(["Morning digest"]);
    expect(liveCommand).toHaveBeenCalledTimes(1);
    expect(liveCommand).toHaveBeenCalledWith({ type: "list_scheduled_tasks" });

    const unsupportedCommand = vi.fn(async (body: { type: string }) => ({
      type: "command_result" as const,
      reqId: "r-unsupported",
      ok: false as const,
      error: { code: "invalid_request", reason: "unsupported_command", retryable: false, message: `unsupported command ${body.type}` },
    }));
    const unsupportedStore = createHostRoutinesStore(makeFakeHostClient(unsupportedCommand) as never);
    expect(await unsupportedStore.listRoutines()).toEqual({
      ok: false,
      kind: "unavailable",
      message: "unsupported command list_scheduled_tasks",
    });
    const created = await unsupportedStore.createRoutine({
      title: "Check",
      prompt: "Run checks",
      enabled: true,
      schedule: { type: "interval", everyMs: 60_000 },
      notificationPolicy: "important_updates",
    });
    expect(created.ok).toBe(false);
    if (!created.ok) expect(created.code).toBe("unavailable");
    expect(unsupportedCommand).toHaveBeenCalledTimes(2);
    expect(unsupportedCommand).toHaveBeenNthCalledWith(1, { type: "list_scheduled_tasks" });
    expect(unsupportedCommand).toHaveBeenNthCalledWith(2, expect.objectContaining({ type: "create_scheduled_task" }));
  });

  it("renders RoutinesGlobalSettingsMain strictly for global defaults with Open Routines link and propagates defaults to RoutineCreatePanel", async () => {
    const onOpenRoutines = vi.fn();
    const { container } = await mountNode(<RoutinesGlobalSettingsMain onOpenRoutines={onOpenRoutines} />);
    await flush();

    expect(container.querySelector("[data-routines-global-settings]")).not.toBeNull();
    expect(container.querySelectorAll("[data-routine-row]")).toHaveLength(0);
    expect(container.querySelector('input[name="routineTitle"]')).toBeNull();

    const openBtn = container.querySelector<HTMLButtonElement>("[data-open-rail-routines]");
    expect(openBtn).not.toBeNull();
    await click(openBtn);
    expect(onOpenRoutines).toHaveBeenCalledTimes(1);

    const fixedTimeRadio = findButton(container, "Fixed time");
    const intervalInput = container.querySelector<HTMLInputElement>('input[name="defaultIntervalMinutes"]');
    const timeInput = container.querySelector<HTMLInputElement>('input[name="defaultTimeOfDay"]');
    const policySelect = container.querySelector<HTMLSelectElement>('select[name="defaultNotificationPolicy"]');
    expect(fixedTimeRadio && intervalInput && timeInput && policySelect).toBeTruthy();

    await click(fixedTimeRadio);
    await fill(intervalInput, "45");
    await fill(timeInput, "07:15");
    await fill(policySelect, "failed_runs_only");
    await click(findButton(container, "Save defaults"));
    expect(container.textContent).toContain("Saved routine defaults.");

    const { store } = makeMemoryStore([]);
    const { container: managerContainer } = await renderRoutinesPage({ store });
    await flush();
    await click(findButton(managerContainer, "Create routine"));
    expect(managerContainer.querySelector<HTMLInputElement>('input[name="timeOfDay"]')?.value).toBe("07:15");
    expect(managerContainer.querySelector<HTMLSelectElement>('select[name="notificationPolicy"]')?.value).toBe("failed_runs_only");

    await setDocLang("ko");
    expect(container.textContent).toContain("루틴 열기");
    expect(container.textContent).toContain("루틴 기본 설정");
  });
});
