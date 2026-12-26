// @vitest-environment jsdom
import { act, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CommandResult } from "../../host/wire.ts";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import { OfflineTransport } from "../../host/transport.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { TeamRoutinesPanel, type TeamRoutinesPanelProps } from "./TeamRoutinesPanel.tsx";
import {
  computeTeamRoutineStages,
  createHostTeamRoutinesCatalog,
  parseInlineTeamRoutinePrompt,
  parseTeamRoutineRefPrompt,
  serializeInlineTeamRoutinePrompt,
  type TeamRoutinesCatalogPort,
} from "./teamRoutinesClient.ts";
import type { CreateRoutineInput, RoutineEntry } from "./types.ts";
import type { TeamRoutineStepView, TeamRoutineView } from "@goat2/contracts-rs";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let container: HTMLDivElement;

beforeEach(() => {
  setWebLocaleForTest("en");
  container = document.createElement("div");
  document.body.append(container);
});

afterEach(() => {
  if (root) act(() => root?.unmount());
  root = null;
  container.remove();
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

async function settle(): Promise<void> {
  await act(async () => {
    for (let index = 0; index < 5; index += 1) await Promise.resolve();
  });
}

function mount(element: React.ReactElement): void {
  root = createRoot(container);
  act(() => root?.render(element));
}

function button(text: string, within: ParentNode = container): HTMLButtonElement {
  const match = Array.from(within.querySelectorAll("button")).find((candidate) => candidate.textContent === text);
  if (!match) throw new Error(`Missing button: ${text}`);
  return match;
}

function field<T extends HTMLElement = HTMLInputElement>(label: string, within: ParentNode = container): T {
  const match = Array.from(within.querySelectorAll("label")).find((candidate) => candidate.textContent === label);
  const element = match?.htmlFor ? within.querySelector(`#${CSS.escape(match.htmlFor)}`) : null;
  if (!element) throw new Error(`Missing field: ${label}`);
  return element as T;
}

function change(element: HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement, value: string): void {
  const prototype = element instanceof HTMLTextAreaElement
    ? HTMLTextAreaElement.prototype
    : element instanceof HTMLSelectElement
      ? HTMLSelectElement.prototype
      : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(prototype, "value")?.set?.call(element, value);
  act(() => element.dispatchEvent(new Event(element instanceof HTMLSelectElement ? "change" : "input", { bubbles: true })));
}

async function click(element: HTMLElement): Promise<void> {
  await act(async () => {
    element.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    await Promise.resolve();
  });
}

async function submitBuilder(): Promise<void> {
  const form = container.querySelector("[data-team-routine-builder] form");
  if (!form) throw new Error("Missing builder form");
  await act(async () => {
    form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    await Promise.resolve();
  });
}

function step(id: string, overrides: Partial<TeamRoutineStepView> = {}): TeamRoutineStepView {
  return { id, prompt: `Run ${id}`, onFailure: "abort", ...overrides };
}

function spec(overrides: Partial<TeamRoutineView> = {}): TeamRoutineView {
  return {
    id: "release",
    name: "Release team",
    enabled: true,
    schedule: { type: "interval", everyMs: 3_600_000 },
    maxParallelSteps: 2,
    steps: [step("prepare")],
    ...overrides,
  };
}

function routine(overrides: Partial<RoutineEntry> = {}): RoutineEntry {
  return {
    id: "scheduled-1",
    title: "Release team",
    prompt: "team-routine:release",
    enabled: true,
    schedule: { type: "interval", everyMs: 3_600_000 },
    nextRunAt: null,
    lastRunAt: null,
    lastRunStatus: "never",
    lastRunError: null,
    lastRunThreadId: null,
    notificationPolicy: "all_runs",
    projectTitle: null,
    createdBy: "user",
    createdByThreadId: null,
    createdByThreadTitle: null,
    createdAt: "2026-12-18T00:00:00.000Z",
    boundThreadId: null,
    ...overrides,
  };
}

function catalogWith(
  routines: readonly TeamRoutineView[] = [],
  issues: { file: string; error: string }[] = [],
): TeamRoutinesCatalogPort & { listTeamRoutines: ReturnType<typeof vi.fn> } {
  return { listTeamRoutines: vi.fn(async () => ({ ok: true as const, routines, issues })) };
}

function renderPanel(overrides: Partial<TeamRoutinesPanelProps> = {}): void {
  const defaults: TeamRoutinesPanelProps = {
    catalog: catalogWith(),
    routines: [],
    bots: [],
    locale: "en",
    onCreateScheduledRoutine: vi.fn(async () => ({ ok: true as const })),
    onToggleEnabled: vi.fn(async () => ({ ok: true as const })),
    onRunNow: vi.fn(async () => ({ ok: true as const })),
    onDeleteScheduledRoutine: vi.fn(async () => ({ ok: true as const })),
  };
  mount(<TeamRoutinesPanel {...defaults} {...overrides} />);
}

describe("team routine pure helpers", () => {
  it("layers a diamond DAG into parallel stages and detects cycles", () => {
    const diamond = [
      step("prepare"),
      step("test", { dependsOn: ["prepare"] }),
      step("docs", { dependsOn: ["prepare"] }),
      step("publish", { dependsOn: ["test", "docs"] }),
    ];
    const result = computeTeamRoutineStages(diamond);
    expect(result.hasCycle).toBe(false);
    expect(result.stages.map((stage) => stage.map((item) => item.id))).toEqual([
      ["prepare"],
      ["test", "docs"],
      ["publish"],
    ]);

    const cycle = computeTeamRoutineStages([
      step("a", { dependsOn: ["c"] }),
      step("b", { dependsOn: ["a"] }),
      step("c", { dependsOn: ["b"] }),
    ]);
    expect(cycle.hasCycle).toBe(true);
    expect(cycle.stages).toEqual([]);
  });

  it("round-trips inline JSON and recognizes only safe references", () => {
    const original = spec({
      id: "release_review",
      name: "Release review",
      gateScript: "git diff --quiet",
      gateTimeoutMs: 2500,
      steps: [
        step("prepare", { gateScript: "exit 0", gateTimeoutMs: 1000 }),
        step("review", { botId: "bot-reviewer", dependsOn: ["prepare"], onFailure: "skip_dependents" }),
      ],
    });
    const prompt = serializeInlineTeamRoutinePrompt({
      id: original.id,
      name: original.name,
      enabled: original.enabled,
      schedule: { type: "interval", everyMs: 3_600_000 },
      maxParallelSteps: original.maxParallelSteps,
      gateScript: original.gateScript ?? null,
      gateTimeoutMs: original.gateTimeoutMs ?? null,
      steps: original.steps,
    });
    expect(prompt.startsWith("goat-team-routine/v1\n")).toBe(true);
    expect(parseInlineTeamRoutinePrompt(prompt)).toEqual(original);
    expect(parseInlineTeamRoutinePrompt(`  ${prompt}\n`)).toEqual(original);
    expect(parseInlineTeamRoutinePrompt("goat-team-routine/v1\nnot-json")).toBeNull();
    const timeoutOnly = serializeInlineTeamRoutinePrompt({
      id: "timeout-only",
      name: "Timeout only",
      enabled: true,
      schedule: { type: "interval", everyMs: 60_000 },
      maxParallelSteps: 1,
      gateTimeoutMs: 1000,
      steps: [step("solo")],
    });
    expect(parseInlineTeamRoutinePrompt(timeoutOnly)?.gateTimeoutMs).toBe(1000);
    expect(parseTeamRoutineRefPrompt("  team-routine:release_review  ")).toBe("release_review");
    expect(parseTeamRoutineRefPrompt("team-routine:../release")).toBeNull();
    expect(parseTeamRoutineRefPrompt("release_review")).toBeNull();
  });

  it("sends list_team_routines and reads the typed host payload", async () => {
    const listed = spec({ sourceFile: "release.json" });
    const command = vi.fn(async (): Promise<CommandResult> => ({
      type: "command_result",
      reqId: "request-1",
      ok: true,
      value: { teamRoutines: { routines: [listed], issues: [{ file: "broken.toml", error: "invalid DAG" }] } },
    }));
    const client = { getSnapshot: () => ({ connection: "open" }), command } as unknown as HostClient;
    const result = await createHostTeamRoutinesCatalog(client).listTeamRoutines();
    expect(command).toHaveBeenCalledWith({ type: "list_team_routines" });
    expect(result).toEqual({
      ok: true,
      routines: [listed],
      issues: [{ file: "broken.toml", error: "invalid DAG" }],
    });
    const disconnected = { getSnapshot: () => ({ connection: "closed" }), command } as unknown as HostClient;
    expect(await createHostTeamRoutinesCatalog(disconnected).listTeamRoutines()).toEqual({ ok: false, kind: "disconnected" });
  });
});

describe("TeamRoutinesPanel", () => {
  it("renders file and inline routines with parallel DAG stages, resolved bots, and parse warnings", async () => {
    const fileSpec = spec({
      sourceFile: "release.json",
      gateScript: "exit 0",
      steps: [
        step("prepare"),
        step("test", { botId: "bot-qa", dependsOn: ["prepare"], onFailure: "continue" }),
        step("docs", { dependsOn: ["prepare"] }),
        step("publish", { dependsOn: ["test", "docs"], onFailure: "skip_dependents" }),
      ],
    });
    const inlineSpec = spec({ id: "inline", name: "Inline team", steps: [step("solo")] });
    const inlinePrompt = serializeInlineTeamRoutinePrompt({
      id: inlineSpec.id,
      name: inlineSpec.name,
      enabled: true,
      schedule: { type: "interval", everyMs: 3_600_000 },
      maxParallelSteps: 2,
      steps: inlineSpec.steps,
    });
    renderPanel({
      catalog: catalogWith([fileSpec], [{ file: "broken.toml", error: "unknown dependency" }]),
      routines: [routine({ id: "inline-schedule", prompt: inlinePrompt })],
      bots: [{ botId: "bot-qa", name: "QA Bot", threadId: "thread-qa" }],
    });
    await settle();

    expect(container.querySelectorAll("[data-team-routine-card]")).toHaveLength(2);
    const fileCard = container.querySelector("[data-team-routine-card='release']")!;
    expect(Array.from(fileCard.querySelectorAll("[data-team-routine-stage]")).map((stage) => stage.textContent)).toEqual([
      expect.stringContaining("Stage 1"),
      expect.stringContaining("Stage 2"),
      expect.stringContaining("Stage 3"),
    ]);
    expect(fileCard.querySelector("[data-team-routine-stage='2']")?.querySelectorAll("[data-team-routine-step]")).toHaveLength(2);
    expect(fileCard.textContent).toContain("QA Bot");
    expect(fileCard.textContent).toContain("Main Bot");
    expect(fileCard.textContent).toContain("After: test, docs");
    expect(fileCard.textContent).toContain("File: release.json");
    expect(container.querySelector("[data-team-routine-card='inline']")?.textContent).toContain("Scheduled inline");
    expect(container.textContent).toContain("Spec validation warnings (1)");
    expect(container.textContent).toContain("broken.toml");
  });

  it("activates an unscheduled file spec through a team-routine reference", async () => {
    const onCreate = vi.fn(async (_input: CreateRoutineInput) => ({ ok: true as const }));
    renderPanel({ catalog: catalogWith([spec({ sourceFile: "release.toml" })]), onCreateScheduledRoutine: onCreate });
    await settle();
    await click(button("Activate schedule"));
    expect(onCreate).toHaveBeenCalledWith({
      title: "Release team",
      prompt: "team-routine:release",
      enabled: true,
      schedule: { type: "interval", everyMs: 3_600_000 },
      notificationPolicy: "all_runs",
      boundThreadId: null,
    });
  });

  it("runs, pauses, resumes, and removes a scheduled team routine", async () => {
    const onRun = vi.fn(async (_id: string) => ({ ok: true as const }));
    const onToggle = vi.fn(async (_id: string, _enabled: boolean) => ({ ok: true as const }));
    const onDelete = vi.fn(async (_id: string) => ({ ok: true as const }));
    const scheduled = routine({ id: "scheduled-release" });
    renderPanel({
      catalog: catalogWith([spec({ sourceFile: "release.toml" })]),
      routines: [scheduled],
      onRunNow: onRun,
      onToggleEnabled: onToggle,
      onDeleteScheduledRoutine: onDelete,
    });
    await settle();
    await click(button("Run now"));
    expect(onRun).toHaveBeenCalledWith("scheduled-release");
    await click(button("Pause"));
    expect(onToggle).toHaveBeenCalledWith("scheduled-release", false);
    await click(button("Remove"));
    expect(onDelete).toHaveBeenCalledWith("scheduled-release");

    act(() => root?.render(
      <TeamRoutinesPanel
        catalog={catalogWith([spec({ sourceFile: "release.toml" })])}
        routines={[routine({ id: "scheduled-release", enabled: false })]}
        bots={[]}
        locale="en"
        onCreateScheduledRoutine={vi.fn()}
        onToggleEnabled={onToggle}
        onRunNow={onRun}
        onDeleteScheduledRoutine={onDelete}
      />,
    ));
    await settle();
    await click(button("Resume"));
    expect(onToggle).toHaveBeenLastCalledWith("scheduled-release", true);
  });

  it("retries a catalog error and then renders the empty state", async () => {
    const listTeamRoutines = vi.fn()
      .mockResolvedValueOnce({ ok: false as const, kind: "error" as const, message: "Catalog offline" })
      .mockResolvedValueOnce({ ok: true as const, routines: [], issues: [] });
    renderPanel({ catalog: { listTeamRoutines } });
    await settle();
    expect(container.textContent).toContain("Could not load team routines");
    expect(container.textContent).toContain("Catalog offline");
    await click(button("Retry"));
    await settle();
    expect(listTeamRoutines).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("No team routines yet");
  });

  it("builds a scheduled inline multi-step DAG", async () => {
    const onCreate = vi.fn(async (_input: CreateRoutineInput) => ({ ok: true as const }));
    renderPanel({
      onCreateScheduledRoutine: onCreate,
      bots: [{ botId: "bot-qa", name: "QA Bot", threadId: "thread-qa" }],
    });
    await settle();
    await click(button("New team routine"));
    change(field("Routine name"), "Release Review");
    change(field<HTMLTextAreaElement>("Step instructions"), "Prepare the release");
    await click(button("Add step"));
    const builderSteps = container.querySelectorAll("[data-team-builder-step]");
    expect(builderSteps).toHaveLength(2);
    change(field("Step ID", builderSteps[1]!), "review");
    change(field("Assigned bot", builderSteps[1]!), "bot-qa");
    change(field("On failure", builderSteps[1]!), "skip_dependents");
    change(field<HTMLTextAreaElement>("Step instructions", builderSteps[1]!), "Review the release");
    await click(builderSteps[1]!.querySelector("input[type='checkbox']")!);
    await submitBuilder();

    expect(onCreate).toHaveBeenCalledTimes(1);
    const input = onCreate.mock.calls[0]?.[0];
    if (!input) throw new Error("Missing created routine input");
    expect(input.title).toBe("Release Review");
    expect(input.schedule).toEqual({ type: "interval", everyMs: 3_600_000 });
    const createdSpec = parseInlineTeamRoutinePrompt(input.prompt);
    expect(createdSpec).toMatchObject({
      id: "release-review",
      name: "Release Review",
      maxParallelSteps: 2,
      steps: [
        { id: "step-1", prompt: "Prepare the release" },
        { id: "review", botId: "bot-qa", prompt: "Review the release", dependsOn: ["step-1"], onFailure: "skip_dependents" },
      ],
    });
    expect(container.querySelector("[data-team-routine-builder]")).toBeNull();
  });

  it("opens a half-written team routine again after the page was left, until it is canceled", async () => {
    const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
    const show = async (open: boolean) => {
      act(() => root?.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>{open
        ? <TeamRoutinesPanel catalog={catalogWith()} routines={[]} bots={[]} locale="en" onCreateScheduledRoutine={async () => ({ ok: true })} onToggleEnabled={async () => ({ ok: true })} onRunNow={async () => ({ ok: true })} onDeleteScheduledRoutine={async () => ({ ok: true })} />
        : null}</HostProvider>));
      await settle();
    };
    root = createRoot(container);
    await show(true);
    await click(button("New team routine"));
    change(field("Routine name"), "Release Review");
    await click(button("Add step"));
    change(field<HTMLTextAreaElement>("Step instructions", container.querySelectorAll("[data-team-builder-step]")[1]!), "Review the release");
    await show(false);
    await show(true);
    expect(field("Routine name").value).toBe("Release Review");
    expect(field<HTMLTextAreaElement>("Step instructions", container.querySelectorAll("[data-team-builder-step]")[1]!).value).toBe("Review the release");
    await click(button("Cancel"));
    await show(false);
    await show(true);
    expect(container.querySelector("[data-team-routine-builder]")).toBeNull();
    client.close();
  });

  it("keeps what was written after a team routine was sent", async () => {
    const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
    let done = () => {};
    const show = async (open: boolean) => {
      act(() => root?.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>{open
        ? <TeamRoutinesPanel catalog={catalogWith()} routines={[]} bots={[]} locale="en" onCreateScheduledRoutine={() => new Promise((resolve) => { done = () => resolve({ ok: true }); })} onToggleEnabled={async () => ({ ok: true })} onRunNow={async () => ({ ok: true })} onDeleteScheduledRoutine={async () => ({ ok: true })} />
        : null}</HostProvider>));
      await settle();
    };
    root = createRoot(container);
    await show(true);
    await click(button("New team routine"));
    change(field("Routine name"), "First");
    change(field<HTMLTextAreaElement>("Step instructions"), "Do it");
    await submitBuilder();
    await show(false);
    await show(true);
    change(field("Routine name"), "Second");
    done();
    await settle();
    expect(field("Routine name").value).toBe("Second");
    client.close();
  });

  it("does not read the list of routines again for every letter typed into the builder", async () => {
    const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
    let passes = 0;
    const routines = new Proxy([routine()], { get(target, key, receiver) { if (key === Symbol.iterator) passes += 1; return Reflect.get(target, key, receiver) as unknown; } });
    root = createRoot(container);
    act(() => root?.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><TeamRoutinesPanel catalog={catalogWith()} routines={routines} bots={[]} locale="en" onCreateScheduledRoutine={async () => ({ ok: true })} onToggleEnabled={async () => ({ ok: true })} onRunNow={async () => ({ ok: true })} onDeleteScheduledRoutine={async () => ({ ok: true })} /></HostProvider>));
    await settle();
    await click(button("New team routine"));
    const before = passes;
    for (const text of ["R", "Re", "Rel"]) change(field("Routine name"), text);
    expect(field("Routine name").value).toBe("Rel");
    expect(passes - before).toBe(0);
    client.close();
  });

  it("shows that a step's bot is gone and saves nothing for it until the person chooses", async () => {
    const onCreate = vi.fn(async (_input: CreateRoutineInput) => ({ ok: true as const }));
    const show = (bots: TeamRoutinesPanelProps["bots"]) => act(() => root?.render(<TeamRoutinesPanel catalog={catalogWith()} routines={[]} bots={bots} locale="en" onCreateScheduledRoutine={onCreate} onToggleEnabled={async () => ({ ok: true })} onRunNow={async () => ({ ok: true })} onDeleteScheduledRoutine={async () => ({ ok: true })} />));
    const qa = { botId: "bot-qa", name: "QA Bot", threadId: "thread-qa" };
    root = createRoot(container);
    show([qa]);
    await settle();
    await click(button("New team routine"));
    change(field("Routine name"), "Release Review");
    change(field<HTMLTextAreaElement>("Step instructions"), "Review the release");
    change(field("Assigned bot"), "bot-qa");
    show([]);
    const chosen = () => field<HTMLSelectElement>("Assigned bot").selectedOptions[0]?.textContent;
    expect(chosen()).toContain("Unavailable");
    await submitBuilder();
    expect(onCreate).not.toHaveBeenCalled();
    expect(container.querySelector("[data-team-routine-builder] [role=alert]")?.textContent).toContain("bot");
    show([qa]);
    expect(chosen()).toBe("QA Bot");
    await submitBuilder();
    expect(parseInlineTeamRoutinePrompt(onCreate.mock.calls[0]![0].prompt)).toMatchObject({ steps: [{ botId: "bot-qa" }] });
  });

  it("rejects a missing name, invalid step data, and duplicate step ids", async () => {
    const onCreate = vi.fn(async (_input: CreateRoutineInput) => ({ ok: true as const }));
    renderPanel({ onCreateScheduledRoutine: onCreate });
    await settle();
    await click(button("New team routine"));
    await submitBuilder();
    expect(container.textContent).toContain("Enter a name for the team routine.");

    change(field("Routine name"), "Invalid team");
    await submitBuilder();
    expect(container.textContent).toContain("Every step needs a valid ID");
    change(field<HTMLTextAreaElement>("Step instructions"), "Do work");
    change(field("Step ID"), "bad id");
    await submitBuilder();
    expect(container.textContent).toContain("Every step needs a valid ID");

    change(field("Step ID"), "same");
    await click(button("Add step"));
    const builderSteps = container.querySelectorAll("[data-team-builder-step]");
    change(field("Step ID", builderSteps[1]!), "same");
    change(field<HTMLTextAreaElement>("Step instructions", builderSteps[1]!), "More work");
    await submitBuilder();
    expect(container.textContent).toContain("Step IDs must be unique.");
    expect(onCreate).not.toHaveBeenCalled();
  });

  it("keeps colliding file and inline specs separate, keys multiple schedules by task id, and ignores unresolvable stems", async () => {
    const onRun = vi.fn(async (_id: string) => ({ ok: true as const }));
    const onDelete = vi.fn(async (_id: string) => ({ ok: true as const }));
    const fileSpec = spec({ id: "release", name: "File Release", sourceFile: "release.toml" });
    const unresolvableFile = spec({ id: "alias-id", name: "Mismatched File", sourceFile: "other.toml" });
    const inlinePrompt = serializeInlineTeamRoutinePrompt({
      id: "release",
      name: "Inline Release",
      enabled: true,
      schedule: { type: "interval", everyMs: 600_000 },
      maxParallelSteps: 1,
      steps: [step("inline-step")],
    });
    renderPanel({
      catalog: catalogWith([fileSpec, unresolvableFile]),
      routines: [
        routine({ id: "sched-file-1", prompt: "team-routine:release" }),
        routine({ id: "sched-file-2", prompt: "team-routine:release" }),
        routine({ id: "sched-inline-1", prompt: inlinePrompt }),
        routine({ id: "sched-mismatched", prompt: "team-routine:alias-id" }),
      ],
      onRunNow: onRun,
      onDeleteScheduledRoutine: onDelete,
    });
    await settle();

    // Expect 4 cards: 2 separate schedules for release.toml, 1 unscheduled card for mismatched other.toml, 1 distinct inline card.
    const cards = Array.from(container.querySelectorAll("[data-team-routine-card]"));
    expect(cards).toHaveLength(4);
    const fileCard1 = container.querySelector("[data-team-routine-key='file-schedule:sched-file-1']")!;
    const fileCard2 = container.querySelector("[data-team-routine-key='file-schedule:sched-file-2']")!;
    const inlineCard = container.querySelector("[data-team-routine-key='inline:sched-inline-1']")!;
    const mismatchCard = container.querySelector("[data-team-routine-key='file:other.toml']")!;
    expect(fileCard1).not.toBeNull();
    expect(fileCard2).not.toBeNull();
    expect(inlineCard).not.toBeNull();
    expect(mismatchCard).not.toBeNull();
    expect(inlineCard.textContent).toContain("Inline Release");
    expect(button("Activate schedule", mismatchCard).disabled).toBe(true);

    await click(button("Run now", fileCard2));
    expect(onRun).toHaveBeenCalledWith("sched-file-2");

    // Inline DAG deletion requires explicit confirmation (cancel preserves, confirm deletes).
    await click(button("Remove", inlineCard));
    expect(onDelete).not.toHaveBeenCalled();
    expect(inlineCard.querySelector("[data-team-routine-delete-confirm]")).not.toBeNull();
    await click(button("Cancel", inlineCard));
    expect(onDelete).not.toHaveBeenCalled();
    expect(inlineCard.querySelector("[data-team-routine-delete-confirm]")).toBeNull();

    await click(button("Remove", inlineCard));
    await click(button("Confirm delete", inlineCard));
    expect(onDelete).toHaveBeenCalledWith("sched-inline-1");
  });

  it("loads cleanly under React StrictMode without stalling in loading state", async () => {
    const catalog = catalogWith([spec({ sourceFile: "release.toml" })]);
    mount(
      <StrictMode>
        <TeamRoutinesPanel
          catalog={catalog}
          routines={[]}
          bots={[]}
          locale="en"
          onCreateScheduledRoutine={vi.fn(async () => ({ ok: true as const }))}
          onToggleEnabled={vi.fn(async () => ({ ok: true as const }))}
          onRunNow={vi.fn(async () => ({ ok: true as const }))}
          onDeleteScheduledRoutine={vi.fn(async () => ({ ok: true as const }))}
        />
      </StrictMode>,
    );
    await settle();
    expect(container.querySelector("[data-team-routine-card='release']")).not.toBeNull();
  });
});
