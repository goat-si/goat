// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../../i18n/groups/settings.ts";
import { RoutinesSettingsMain } from "../RoutinesSettingsPage.tsx";
import type { CreateRoutineInput, RoutineEntry, RoutinesStorePort } from "./types.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

function createStubStore(
  initial: readonly RoutineEntry[] = [],
  onCreate?: (input: CreateRoutineInput) => void,
): RoutinesStorePort {
  let routines = [...initial];
  return {
    listRoutines: vi.fn(async () => ({ ok: true as const, routines: [...routines], timeZone: "UTC" })),
    createRoutine: vi.fn(async (input: CreateRoutineInput) => {
      onCreate?.(input);
      const entry: RoutineEntry = {
        id: `routine-${routines.length + 1}`,
        title: input.title,
        prompt: input.prompt,
        enabled: true,
        schedule: input.schedule,
        nextRunAt: null,
        lastRunAt: null,
        lastRunStatus: "never",
        lastRunError: null,
        lastRunThreadId: null,
        notificationPolicy: input.notificationPolicy,
        projectTitle: null,
        createdBy: "user",
        createdByThreadId: null,
        createdByThreadTitle: null,
        createdAt: "2026-12-13T00:00:00.000Z",
        boundThreadId: input.boundThreadId ?? null,
      };
      routines = [entry, ...routines];
      return { ok: true as const, routine: entry };
    }),
    updateRoutine: vi.fn(async () => ({ ok: true as const })),
    setRoutineEnabled: vi.fn(async () => ({ ok: true as const })),
    runRoutineNow: vi.fn(async () => ({ ok: true as const })),
    deleteRoutine: vi.fn(async () => ({ ok: true as const })),
  };
}

beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

describe("Routines empty-state starter gallery", () => {
  it("renders 3 starter templates in empty state, pre-fills RoutineCreatePanel on click, and clears template after header Close", async () => {
    const created: CreateRoutineInput[] = [];
    const store = createStubStore([], (input) => created.push(input));

    await act(async () => {
      root.render(<RoutinesSettingsMain store={store} />);
    });

    const starters = host.querySelectorAll("[data-routine-starter]");
    expect(starters.length).toBe(3);

    // Click the first starter ("pr-triage").
    const prStarter = host.querySelector('[data-routine-starter="pr-triage"]') as HTMLButtonElement;
    expect(prStarter).not.toBeNull();
    await act(async () => {
      prStarter.click();
    });

    // Form should open pre-filled with the template's title, prompt, and 09:00 fixed_time schedule.
    const titleInput = host.querySelector('input[name="routineTitle"]') as HTMLInputElement;
    const promptInput = host.querySelector('textarea[name="routinePrompt"]') as HTMLTextAreaElement;
    const timeInput = host.querySelector('input[name="timeOfDay"]') as HTMLInputElement;
    expect(titleInput.value).toBe("Daily PR & build triage");
    expect(promptInput.value).toContain("open pull requests");
    expect(timeInput.value).toBe("09:00");

    // Closing via header toggleCreate and re-opening via Create routine must open a blank form (no stale template).
    const headerClose = host.querySelector('header button[data-routine-btn="secondary"]') as HTMLButtonElement;
    expect(headerClose).not.toBeNull();
    await act(async () => {
      headerClose.click();
    });
    expect(host.querySelectorAll("[data-routine-starter]").length).toBe(3);

    const headerCreate = host.querySelector('header button[data-routine-btn="primary"]') as HTMLButtonElement;
    expect(headerCreate).not.toBeNull();
    await act(async () => {
      headerCreate.click();
    });
    const freshTitleInput = host.querySelector('input[name="routineTitle"]') as HTMLInputElement;
    expect(freshTitleInput.value).toBe("");

    // Now close and click the weekly release starter and submit it end-to-end.
    const closeAgain = host.querySelector('header button[data-routine-btn="secondary"]') as HTMLButtonElement;
    await act(async () => {
      closeAgain.click();
    });
    const releaseStarter = host.querySelector(
      '[data-routine-starter="release-hygiene"]',
    ) as HTMLButtonElement;
    await act(async () => {
      releaseStarter.click();
    });

    const form = host.querySelector("form") as HTMLFormElement;
    expect(form).not.toBeNull();
    await act(async () => {
      form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });

    expect(created).toHaveLength(1);
    expect(created[0]?.title).toBe("Weekly release & dependency hygiene");
    expect(created[0]?.schedule).toEqual({
      type: "fixed_time",
      timeOfDay: "09:00",
      weekdays: [1],
    });
    // Once a routine exists, the empty-state starter gallery is gone.
    expect(host.querySelector("[data-routine-starters]")).toBeNull();
  });
});
