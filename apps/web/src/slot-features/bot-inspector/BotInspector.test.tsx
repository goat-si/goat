// @vitest-environment jsdom
// Bot inspector redesign: centered 56px hero face + name (no subtitle or top-right Edit button), centered 3-way
// segmented pill ([ Activity | Library | ⚙ ]) with roving-tabindex arrow/Home/End navigation, grouped rounded cards in
// Activity with zero footnote prose underneath Computers and a quiet bottom collapsible Suggested section (collapsed by
// default), lazy Library tab (D6), and inline Settings tab (Identity + Configuration cards).
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../../host/client.ts";
import { completeConfirmDialogClose, readConfirmDialogState, respondToConfirmDialog } from "../../confirmDialog.ts";
import { click, flush, mountBotHome, setUpDom, tearDown, waitFor } from "../../bot-home/botHomeAppHarness.tsx";
import type { FakeHost } from "../../host/fakeHost.ts";
import { fakeRoutine, type FakeRoutines } from "../../host/fakeRoutines.ts";
import { slackStatusStore } from "./connectStatus.ts";
import { libraryItems } from "./libraryItems.ts";

vi.mock("./libraryItems.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./libraryItems.ts")>();
  return { ...actual, libraryItems: vi.fn(actual.libraryItems) };
});

// The whole App mounts per test; on a loaded machine that alone can take seconds.
vi.setConfig({ testTimeout: 30_000 });
beforeEach(() => { setUpDom(); vi.mocked(libraryItems).mockClear(); });
afterEach(tearDown);

const q = (root: ParentNode, sel: string) => root.querySelector<HTMLElement>(sel);
const qa = (root: ParentNode, sel: string) => [...root.querySelectorAll<HTMLElement>(sel)];

describe("inspector hero header and 3-way segmented tabs", () => {
  it("renders a centered hero with 56px face and name, omitting the role subtitle and top-right Edit button", async () => {
    const { container } = await mountBotHome();
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    const hero = q(panel, "[data-inspector-hero]")!;
    expect(hero).not.toBeNull();
    // From 56 px a face looks at the pointer.
    expect(q(hero, "[data-face]")?.dataset.faceTier).toBe("hero");
    expect(q(hero, "h2")?.textContent).toBe("Reviewer");
    expect(q(hero, "[data-inspector-role]")).toBeNull();
    expect(q(hero, "[data-inspector-edit]")).toBeNull();
  });

  it("renders centered [ Activity | Library | ⚙ ] tabs with full Arrow/Home/End roving-tabindex navigation", async () => {
    const { container } = await mountBotHome();
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    const tablist = q(panel, "[role=tablist]")!;
    const tabs = qa(tablist, "[role=tab]");
    expect(tabs.map((t) => t.dataset.inspectorTab)).toEqual(["activity", "library", "settings"]);
    expect(tabs[0]!.textContent).toContain("Activity");
    expect(q(tabs[0]!, "[data-inspector-activity-badge]")?.textContent).toBe("1");
    expect(tabs[1]!.textContent).toBe("Library");
    // Settings tab is icon-only (no text) with an aria-label; its hover hint is the app tooltip, not a native title.
    expect(tabs[2]!.textContent).toBe("");
    expect(tabs[2]!.getAttribute("aria-label")).toBe("Settings");
    expect(tabs[2]!.hasAttribute("title")).toBe(false);
    expect(tabs[2]!.querySelector('svg[aria-hidden="true"]')).not.toBeNull();

    expect(tabs.map((t) => t.getAttribute("aria-selected"))).toEqual(["true", "false", "false"]);
    expect(tabs.map((t) => t.tabIndex)).toEqual([0, -1, -1]);
    expect(q(panel, "[role=tabpanel]")!.getAttribute("aria-labelledby")).toBe(tabs[0]!.id);

    // Click Library
    await click(tabs[1]!, "Library");
    expect(q(panel, '[data-inspector-panel="library"]')).not.toBeNull();
    expect(q(panel, '[data-inspector-panel="activity"]')).toBeNull();
    expect(q(panel, "[data-bot-library]")).not.toBeNull();
    expect(q(panel, '[data-inspector-tab="library"]')!.getAttribute("aria-selected")).toBe("true");

    // ArrowRight -> Settings
    await act(async () => {
      q(panel, '[data-inspector-tab="library"]')!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(q(panel, '[data-inspector-tab="settings"]')!.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(q(panel, '[data-inspector-tab="settings"]'));
    expect(q(panel, '[data-inspector-panel="settings"]')).not.toBeNull();
    expect(q(panel, "[data-bot-library]")).toBeNull();

    // ArrowRight wraps -> Activity
    await act(async () => {
      q(panel, '[data-inspector-tab="settings"]')!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(q(panel, '[data-inspector-tab="activity"]')!.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(q(panel, '[data-inspector-tab="activity"]'));

    // ArrowLeft wraps -> Settings
    await act(async () => {
      q(panel, '[data-inspector-tab="activity"]')!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true }));
    });
    expect(q(panel, '[data-inspector-tab="settings"]')!.getAttribute("aria-selected")).toBe("true");

    // Home -> Activity, End -> Settings
    await act(async () => {
      q(panel, '[data-inspector-tab="settings"]')!.dispatchEvent(new KeyboardEvent("keydown", { key: "Home", bubbles: true }));
    });
    expect(q(panel, '[data-inspector-tab="activity"]')!.getAttribute("aria-selected")).toBe("true");
    await act(async () => {
      q(panel, '[data-inspector-tab="activity"]')!.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true }));
    });
    expect(q(panel, '[data-inspector-tab="settings"]')!.getAttribute("aria-selected")).toBe("true");
  });
});

describe("Library is lazy (D6)", () => {
  it("projects the chat's files only after the Library tab opens", async () => {
    const { container } = await mountBotHome();
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    await waitFor(() => q(panel, "[data-bot-tasks-list], [data-task]") ?? q(panel, '[data-inspector-panel="activity"]'), "the Activity tab");
    expect(vi.mocked(libraryItems)).not.toHaveBeenCalled();
    await click(q(panel, '[data-inspector-tab="settings"]'), "Settings");
    expect(vi.mocked(libraryItems)).not.toHaveBeenCalled();
    await click(q(panel, '[data-inspector-tab="library"]'), "Library");
    await waitFor(() => vi.mocked(libraryItems).mock.calls.length > 0, "the Library projection");
    const memory = q(panel, "[data-library-memory] [data-library-open-memory]")!;
    expect(memory.textContent).toBe("Open Memory");
  });
});

describe("Settings tab (⚙): Identity & Configuration cards", () => {
  it("shows Identity and Configuration cards and wires every action back to the chat", async () => {
    const { container, store } = await mountBotHome();
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    await click(q(panel, '[data-inspector-tab="settings"]'), "Settings tab");

    const identity = q(panel, '[data-inspector-section="identity"]')!;
    expect(q(identity, "[data-inspector-role]")?.textContent).toBe("Reviews PRs when they open");
    const edit = q(identity, "[data-inspector-edit]")!;
    expect(edit.getAttribute("aria-label")).toBe("Edit Reviewer in Settings");
    expect(edit.textContent).toContain("Edit bot profile & appearance");
    await click(edit, "Edit profile");
    expect(store.get()).toMatchObject({ mode: "settings", settingsPath: "/settings/goat-bot", settingsSearch: { botId: "reviewer" }, returnTo: { botId: "reviewer" } });
    const banner = await waitFor(() => q(document.body, '[data-return-banner="reviewer"]'), "the return banner");
    await click(q(banner, "[data-return-banner-back]"), "Back");
    expect(store.get()).toMatchObject({ mode: "bots", botId: "reviewer", returnTo: null });

    // Reopen Settings tab and verify Configuration rows
    await click(await waitFor(() => q(container, '[data-bot-inspector="reviewer"] [data-inspector-tab="settings"]'), "Settings tab"), "Settings tab");
    const config = q(container, '[data-inspector-section="configuration"]')!;
    expect(q(config, '[data-settings-row="memory"]')?.textContent).toContain("Instructions & Memory");
    expect(q(config, '[data-settings-row="routines"]')?.textContent).toContain("Routines");
    expect(q(config, '[data-settings-row="machines"]')?.textContent).toContain("Computers & Machines");
    expect(q(config, '[data-settings-row="channels"]')?.textContent).toContain("Channels");

    await click(q(config, '[data-settings-row="memory"]'), "Instructions & Memory");
    expect(store.get()).toMatchObject({ mode: "settings", settingsPath: "/settings/memory", returnTo: { botId: "reviewer" } });
    await click(await waitFor(() => q(document.body, "[data-return-banner-back]"), "Back"), "Back");

    await click(await waitFor(() => q(container, '[data-inspector-tab="settings"]'), "Settings tab"), "Settings tab");
    await click(q(container, '[data-settings-row="machines"]'), "Computers & Machines");
    expect(store.get()).toMatchObject({ mode: "settings", settingsPath: "/settings/machines", returnTo: { botId: "reviewer" } });
    await click(await waitFor(() => q(document.body, "[data-return-banner-back]"), "Back"), "Back");

    await click(await waitFor(() => q(container, '[data-inspector-tab="settings"]'), "Settings tab"), "Settings tab");
    await click(q(container, '[data-settings-row="channels"]'), "Channels");
    expect(store.get()).toMatchObject({ mode: "settings", settingsPath: "/settings/channels", returnTo: { botId: "reviewer" } });
    await click(await waitFor(() => q(document.body, "[data-return-banner-back]"), "Back"), "Back");

    await click(await waitFor(() => q(container, '[data-inspector-tab="settings"]'), "Settings tab"), "Settings tab");
    await click(q(container, '[data-settings-row="routines"]'), "Routines");
    expect(store.get()).toMatchObject({ mode: "routines", returnTo: { botId: "reviewer" } });
  });
});

describe("Activity: Tasks, Routines, Computers, quiet bottom collapsible Suggested", () => {
  it("suggests nothing it cannot back: the demo host has no Slack and no routines service", async () => {
    const { container } = await mountBotHome();
    await waitFor(() => q(container, '[data-bot-inspector="reviewer"] [data-bot-routines]')?.textContent?.includes("doesn't support routines"), "routines to settle");
    await flush(50);
    expect(q(container, "[data-suggestion]")).toBeNull();
    expect(q(container, '[data-inspector-section="suggested"]')).toBeNull();
  });

  it("places Suggested at the very bottom, collapsed by default; Show expands and Hide removes one for good", async () => {
    const { container, store } = await mountBotHome({}, withSlackNotSetUpAndNoRoutines);
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    const suggestedSection = await waitFor(() => q(panel, '[data-inspector-section="suggested"]'), "Suggested footer");

    // Suggested sits at the very bottom (last child of BotOverviewBody, after Computers)
    const body = q(panel, "[data-bot-overview-body]")!;
    expect(body.lastElementChild).toBe(suggestedSection);

    // Collapsed by default
    const toggle = q(suggestedSection, "[data-suggestions-toggle]")!;
    const list = q(suggestedSection, "[data-suggestions-list]")!;
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(toggle.textContent).toBe("Show");
    expect(list.hidden).toBe(true);

    // Clicking Show expands the grouped suggestion rows
    await click(toggle, "Show suggestions");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(toggle.textContent).toBe("Hide");
    expect(list.hidden).toBe(false);
    expect(qa(panel, "[data-suggestion]").map((c) => c.dataset.suggestion)).toEqual(["connect-slack", "create-routine"]);

    const hide = q(panel, '[data-suggestion-hide="connect-slack"]')!;
    expect(hide.getAttribute("aria-label")).toBe("Hide suggestion: Connect Slack");
    await click(hide, "Hide");
    expect(store.get().hiddenBotSuggestions).toEqual(["connect-slack"]);
    expect(qa(panel, "[data-suggestion]").map((c) => c.dataset.suggestion)).toEqual(["create-routine"]);
  });

  it("a suggestion's action opens its real flow and keeps the chat as the way back", async () => {
    const { container, store } = await mountBotHome({}, withSlackNotSetUpAndNoRoutines);
    const toggle = await waitFor(() => q(container, "[data-suggestions-toggle]"), "the Suggested Show button");
    await click(toggle, "Show suggestions");
    const slack = await waitFor(() => q(container, '[data-suggestion-action="connect-slack"]'), "the Connect Slack action");
    expect(slack.textContent).toBe("Set up Slack");
    await click(slack, "Set up Slack");
    expect(store.get()).toMatchObject({ mode: "settings", settingsPath: "/settings/channels", settingsSearch: { channel: "slack" }, returnTo: { botId: "reviewer" } });
    await click(await waitFor(() => q(document.body, "[data-return-banner-back]"), "the return banner"), "Back");
    const toggleAgain = await waitFor(() => q(container, "[data-suggestions-toggle]"), "Suggested Show button after return");
    await click(toggleAgain, "Show suggestions");
    const routine = await waitFor(() => q(container, '[data-suggestion-action="create-routine"]'), "the Create a routine action");
    await click(routine, "Open Routines");
    expect(store.get()).toMatchObject({ mode: "routines", returnTo: { botId: "reviewer" } });
    expect(await waitFor(() => q(document.body, '[data-return-banner="reviewer"]'), "the banner on Routines")).not.toBeNull();
  });

  it("peeks a task in the panel and opens it in Threads in one click", async () => {
    const { container, store } = await mountBotHome();
    const task = await waitFor(() => q(container, '[data-bot-inspector="reviewer"] [data-task="t-review-7712"]'), "the Reviewer task");
    await click(task, "the task");
    await waitFor(() => q(container, '[data-worker-panel="t-review-7712"]'), "the task peek");
    const open = await waitFor(() => q(container, "[data-worker-open-in-threads]"), "Open in Threads");
    expect(open.textContent?.trim()).toBe("Open in Threads");
    await click(open, "Open in Threads");
    expect(store.get()).toMatchObject({ mode: "threads", threadId: "t-review-7712" });
  });

  it("omits both the verbose Computers scope footnote and the old bottom Customize card from Activity", async () => {
    const { container } = await mountBotHome();
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    expect(q(panel, "[data-bot-routines]")).not.toBeNull();
    expect(q(panel, "[data-bot-computers]")).not.toBeNull();
    expect(q(panel, "[data-computers-scope]")).toBeNull();
    expect(q(panel, "[data-inspector-customize]")).toBeNull();
  });
});

describe("Activity: Routines belong to this bot", () => {
  const codingCrons = [
    taskView("inbox", "레인 받은편지함", "t-coordinator"),
    taskView("nightly", "mac-studio: Nightly update", null),
    taskView("sweep", "GOAT2 unblock sweep", "t-coding-thread"),
  ];

  it("lists none of the host's other routines and offers Create a routine in the bottom Suggested section", async () => {
    const { container } = await mountBotHome({}, (client) => withRoutines(client, codingCrons));
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    await waitFor(() => q(panel, "[data-routines-empty]"), "the empty Routines card");
    expect(qa(panel, "[data-routine-row]")).toHaveLength(0);
    expect(q(panel, "[data-bot-routines]")?.textContent).not.toContain("Nightly update");
    await waitFor(() => q(panel, '[data-suggestion="create-routine"]'), "the Create a routine suggestion");
  });

  it("shows this bot's own routine and no other", async () => {
    const { container } = await mountBotHome({}, (client) => withRoutines(client, [...codingCrons, taskView("mine", "Review digest", "t-reviewer")]));
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    await waitFor(() => qa(panel, "[data-routine-row]").length > 0, "the bot's routine");
    expect(qa(panel, "[data-routine-row]").map((row) => row.dataset.routineRow)).toEqual(["mine"]);
    expect(q(panel, '[data-suggestion="create-routine"]')).toBeNull();
  });

  it("New routine opens the Routines form bound to this bot and saving sends its chat as boundThreadId", async () => {
    const sent: Array<Record<string, unknown>> = [];
    const { container, store } = await mountBotHome({}, (client) => withRoutines(client, codingCrons, sent));
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    await waitFor(() => q(panel, "[data-routines-empty]"), "the empty Routines card");
    await click(q(panel, "button[data-routines-new]"), "New routine");
    expect(store.get()).toMatchObject({ mode: "routines", returnTo: { botId: "reviewer" }, routineDraftBotId: "reviewer" });
    await waitFor(() => q(document.body, '[data-return-banner="reviewer"]'), "the banner back to Reviewer");
    const botSelect = await waitFor(() => document.body.querySelector<HTMLSelectElement>("select[data-routine-bot-select]"), "the bot field of the new routine form");
    expect(botSelect.value).toBe("t-reviewer");
    expect(botSelect.selectedOptions[0]?.textContent).toBe("Reviewer");

    const title = document.body.querySelector<HTMLInputElement>('input[name="routineTitle"]')!;
    const prompt = document.body.querySelector<HTMLTextAreaElement>('textarea[name="routinePrompt"]')!;
    await act(async () => { setValue(title, "Review digest"); setValue(prompt, "Summarize open reviews"); });
    await click(botSelect.form!.querySelector('button[type="submit"]'), "Save routine");
    await waitFor(() => sent.find((f) => f.type === "create_scheduled_task"), "create_scheduled_task");
    expect(sent.find((f) => f.type === "create_scheduled_task")).toMatchObject({
      type: "create_scheduled_task",
      title: "Review digest",
      prompt: "Summarize open reviews",
      boundThreadId: "t-reviewer",
    });
    await waitFor(() => store.get().routineDraftBotId == null, "the draft to clear");
  });
});

describe("Activity: routines of a bot on another computer (#7636)", () => {
  const STUDIO = { nodeId: "studio-node", name: "Mac Studio" };
  const served = (client: HostClient, host: { current: FakeRoutines | null }) => {
    // The harness hands out the client before the first render; its transport is the demo host.
    const fake = (client as unknown as { transport: FakeHost }).transport;
    host.current = fake.serveRoutines([
      { machine: { nodeId: "demo-local", name: "MacBook Pro" }, online: true, tasks: [fakeRoutine("here", "Same chat id here", "x", { boundThreadId: "t-reviewer" })] },
      { machine: STUDIO, online: true, tasks: [fakeRoutine("there", "Review digest", "Summarize open reviews", { boundThreadId: "t-reviewer" }), fakeRoutine("other", "Nightly build", "x")] },
    ]);
  };

  it("lists the bot's routines from its own computer and switches them there", async () => {
    const routines: { current: FakeRoutines | null } = { current: null };
    const { container } = await mountBotHome({}, (client) => served(client, routines), STUDIO);
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    await waitFor(() => qa(panel, "[data-routine-row]").length > 0, "the bot's routine");
    expect(qa(panel, "[data-routine-row]").map((row) => row.dataset.routineRow)).toEqual(["there"]);
    await click(q(panel, '[data-routine-row="there"] [role="switch"]'), "the switch");
    await waitFor(() => routines.current!.seen.some((frame) => frame.type === "update_scheduled_task"), "the change");
    expect(routines.current!.seen.find((frame) => frame.type === "update_scheduled_task")).toMatchObject({ scheduledTaskId: "there", enabled: false, machine: STUDIO });
    expect(routines.current!.seen.every((frame) => frame.machine?.nodeId === STUDIO.nodeId)).toBe(true);
  });

  it("opens Routines on the bot's computer", async () => {
    const { container, store } = await mountBotHome({}, (client) => served(client, { current: null }), STUDIO);
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    await waitFor(() => qa(panel, "[data-routine-row]").length > 0, "the bot's routine");
    await click(q(panel, "button[data-routines-new]"), "New routine");
    expect(store.get()).toMatchObject({ mode: "routines", routineDraftBotId: "reviewer", routinesMachineId: "studio-node" });
  });

  it("shows none with a home host that cannot reach them", async () => {
    const { container } = await mountBotHome({}, undefined, STUDIO);
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    await waitFor(() => q(panel, "[data-bot-computers]"), "the Activity tab");
    expect(q(panel, "[data-bot-routines]")).toBeNull();
  });
});

function setValue(el: HTMLInputElement | HTMLTextAreaElement, value: string) {
  const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value")?.set?.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
}

function taskView(id: string, title: string, boundThreadId: string | null) {
  return {
    routineMode: null, scheduledTaskId: id, title, prompt: title, enabled: true, projectId: "default", boundThreadId, freshSession: false,
    schedule: { type: "interval", everyMs: 3_600_000 }, notificationPolicy: "all_runs", nextRunAt: null, lastRunStatus: "never", lastRun: null,
    recentRuns: [], recentRunsIncomplete: false, lastRunError: null, runCount: 0, lastRunAt: null, webhookUrl: null,
    webhookUrlUnavailableReason: null, webhookSignature: null, webhookSignatureSecretRef: null,
  };
}

/** A host serving these scheduled tasks (and creating new ones), recording every scheduled-task frame in `sent`. */
function withRoutines(client: HostClient, tasks: ReturnType<typeof taskView>[], sent: Array<Record<string, unknown>> = []) {
  const list = [...tasks];
  const real = client.command.bind(client);
  vi.spyOn(client, "command").mockImplementation(((frame: Parameters<HostClient["command"]>[0], ...rest: unknown[]) => {
    const body = frame as unknown as Record<string, unknown>;
    if (body.type === "list_scheduled_tasks") return Promise.resolve({ type: "command_result", reqId: "routines", ok: true, value: { scheduledTasks: list } });
    if (body.type === "create_scheduled_task") {
      sent.push(body);
      const created = taskView("created", String(body.title), typeof body.boundThreadId === "string" ? body.boundThreadId : null);
      list.unshift(created);
      return Promise.resolve({ type: "command_result", reqId: "create", ok: true, value: { scheduledTask: created } });
    }
    return (real as (...args: unknown[]) => ReturnType<HostClient["command"]>)(frame, ...rest);
  }) as HostClient["command"]);
}

/** A host with Slack served but not set up and an empty routines list (the demo host serves neither). */
function withSlackNotSetUpAndNoRoutines(client: HostClient) {
  slackStatusStore(client, async () => ({ kind: "ready", config: null, linkedUsers: [] }));
  const real = client.command.bind(client);
  vi.spyOn(client, "command").mockImplementation(((frame: Parameters<HostClient["command"]>[0], ...rest: unknown[]) =>
    frame.type === "list_scheduled_tasks"
      ? Promise.resolve({ type: "command_result", reqId: "routines", ok: true, value: { scheduledTasks: [] } })
      : (real as (...args: unknown[]) => ReturnType<HostClient["command"]>)(frame, ...rest)) as HostClient["command"]);
}

describe("Activity counts filter the lists (#7221)", () => {
  it("filters to one bucket, gives the full list back, and lets go when the bucket empties", async () => {
    const { container, host } = await mountBotHome();
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    const bucket = (id: string) => panel.querySelector<HTMLButtonElement>('button[data-bot-activity-bucket="' + id + '"]')!;
    const tasks = () => qa(panel, "[data-task]").map((row) => row.dataset.task);
    const all = await waitFor(() => (tasks().length > 1 ? tasks() : null), "the task list");
    expect(all).toContain("t-fix-empty");

    await click(bucket("running"), "Running");
    expect(bucket("running").getAttribute("aria-pressed")).toBe("true");
    expect(tasks()).toEqual(["t-fix-empty"]);
    await click(bucket("running"), "Running again");
    expect(bucket("running").getAttribute("aria-pressed")).toBe("false");
    expect(tasks()).toEqual(all);

    // The one running task ends while its filter is on: the list must not stay empty behind a count that is gone.
    await click(bucket("running"), "Running");
    bucket("running").focus();
    const fake = host as unknown as { world: { threads: Record<string, unknown> }; touch(t: unknown, patch: unknown): void };
    await act(async () => { fake.touch(fake.world.threads["t-fix-empty"], { status: "idle", latestRunOutcome: "completed" }); });
    await waitFor(() => bucket("running") === null, "the empty Running count to leave");
    await waitFor(() => (document.activeElement as HTMLElement | null)?.dataset.inspectorSection === "tasks", "the focus on the task list");
    expect(tasks().length).toBeGreaterThan(1);
  });

  it("never moves the person off another tab when the filtered bucket empties there", async () => {
    const { container, host } = await mountBotHome();
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    const bucket = () => panel.querySelector<HTMLButtonElement>('button[data-bot-activity-bucket="running"]')!;
    await waitFor(bucket, "the Running count");
    await click(bucket(), "Running");
    await click(q(panel, '[data-inspector-tab="library"]'), "Library");
    const fake = host as unknown as { world: { threads: Record<string, unknown> }; touch(t: unknown, patch: unknown): void };
    await act(async () => { fake.touch(fake.world.threads["t-fix-empty"], { status: "idle", latestRunOutcome: "completed" }); });
    // Cards publish in batches (CARD_PUBLISH_MS): the tab's own count says when the ended task has reached the panel.
    await waitFor(() => q(panel, "[data-inspector-activity-badge]") === null, "the Activity count to empty");
    expect(q(panel, '[data-inspector-tab="library"]')!.getAttribute("aria-selected")).toBe("true");
    await click(q(panel, '[data-inspector-tab="activity"]'), "Activity");
    expect(bucket()).toBeNull();
    expect(qa(panel, "[data-task]").length).toBeGreaterThan(1);
  });
});

describe("Reset session asks first", () => {
  it("sends nothing until the question that names the loss is confirmed", async () => {
    const sent: string[] = [];
    const { container } = await mountBotHome({}, (client) => {
      const real = client.command.bind(client) as (...args: unknown[]) => ReturnType<HostClient["command"]>;
      client.command = ((frame: { type: string }, ...rest: unknown[]) => { sent.push(frame.type); return real(frame, ...rest); }) as HostClient["command"];
    });
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    await click(q(panel, '[data-inspector-tab="settings"]'), "Settings");
    const asked = () => { const state = readConfirmDialogState(); return state.status === "confirming" ? state : null; };
    const press = () => click(q(panel, '[data-settings-row="reset-session"]'), "Reset session");
    await press();
    await flush(20);
    expect(sent).not.toContain("clear_session");
    expect(asked()?.message).toContain('"Reviewer"');
    expect(asked()?.labels).toEqual({ confirm: "Reset session" });
    await act(async () => { respondToConfirmDialog(false); completeConfirmDialogClose(); });
    expect(sent).not.toContain("clear_session");
    await press();
    await act(async () => { respondToConfirmDialog(true); completeConfirmDialogClose(); });
    await waitFor(() => sent.includes("clear_session"), "the reset");
    await waitFor(() => q(panel, '[data-bot-inspector-reset-feedback="ok"]'), "the answer");
  });
});
