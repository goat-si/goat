// @vitest-environment jsdom
// W5 S5a bot inspector (PRD v3 A1, A2, A4, D6): a 64 px face with name, role and Edit, real Home | Library tabs, a Home
// scroll with at most two hideable Suggested steps, Tasks with an in-panel peek and Open in Threads, Routines, Computers
// kept apart from the bot's own work and Customize; Library is computed only once its tab opens; every link out keeps
// the chat as the way back.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import { click, mountBotHome, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";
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
const inspector = (container: HTMLElement) => q(container, '[data-bot-inspector="reviewer"]')!;

describe("inspector header and tabs", () => {
  it("shows the bot's face, name and role, and Edit opens Settings > Bots for this bot with a way back", async () => {
    const { container, store } = await mountBotHome();
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    expect(q(panel, "h2")?.textContent).toBe("Reviewer");
    expect(q(panel, "[data-inspector-role]")?.textContent).toBe("Reviews PRs when they open");
    const edit = q(panel, "[data-inspector-edit]")!;
    expect(edit.getAttribute("aria-label")).toBe("Edit Reviewer in Settings");
    await click(edit, "Edit");
    expect(store.get()).toMatchObject({ mode: "settings", settingsPath: "/settings/goat-bot", settingsSearch: { botId: "reviewer" }, returnTo: { botId: "reviewer" } });
    const banner = await waitFor(() => q(document.body, '[data-return-banner="reviewer"]'), "the return banner");
    await click(q(banner, "[data-return-banner-back]"), "Back");
    expect(store.get()).toMatchObject({ mode: "bots", botId: "reviewer", returnTo: null });
  });

  it("has real Home | Library tabs: Home first, Library in the panel, arrow keys move between them", async () => {
    const { container } = await mountBotHome();
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    const tablist = q(panel, "[role=tablist]")!;
    const tabs = qa(tablist, "[role=tab]");
    expect(tabs.map((t) => t.textContent)).toEqual(["Home", "Library"]);
    expect(tabs.map((t) => t.getAttribute("aria-selected"))).toEqual(["true", "false"]);
    expect(tabs.map((t) => t.tabIndex)).toEqual([0, -1]);
    expect(q(panel, "[role=tabpanel]")!.getAttribute("aria-labelledby")).toBe(tabs[0]!.id);

    await click(tabs[1]!, "Library");
    expect(q(panel, '[data-inspector-panel="library"]')).not.toBeNull();
    expect(q(panel, '[data-inspector-panel="home"]')).toBeNull();
    expect(q(panel, "[data-bot-library]")).not.toBeNull();
    // Library stays in the panel: no jump to Settings > Memory.
    expect(q(panel, '[data-inspector-tab="library"]')!.getAttribute("aria-selected")).toBe("true");

    await act(async () => { q(panel, '[data-inspector-tab="library"]')!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true })); });
    expect(q(panel, '[data-inspector-tab="home"]')!.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(q(panel, '[data-inspector-tab="home"]'));
    expect(q(panel, "[data-bot-library]")).toBeNull();
  });
});

describe("Library is lazy (D6)", () => {
  it("projects the chat's files only after the Library tab opens", async () => {
    const { container } = await mountBotHome();
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    await waitFor(() => q(panel, "[data-bot-tasks], [data-task]") ?? q(panel, '[data-inspector-panel="home"]'), "the Home tab");
    expect(vi.mocked(libraryItems)).not.toHaveBeenCalled();
    await click(q(panel, '[data-inspector-tab="library"]'), "Library");
    await waitFor(() => vi.mocked(libraryItems).mock.calls.length > 0, "the Library projection");
    // A separate Memory entry, never mixed with files; it opens Settings > Memory with a way back.
    const memory = q(panel, "[data-library-memory] [data-library-open-memory]")!;
    expect(memory.textContent).toBe("Open Memory");
  });
});

describe("Home: Suggested, Tasks, Computers, Customize", () => {
  it("suggests nothing it cannot back: the demo host has no Slack and no routines service", async () => {
    const { container } = await mountBotHome();
    await waitFor(() => q(container, '[data-bot-inspector="reviewer"] [data-bot-routines]')?.textContent?.includes("doesn't support routines"), "routines to settle");
    await waitFor(() => q(container, '[data-connect-hub-line="channels"]')?.textContent?.includes("Not on this host"), "Slack to settle");
    expect(q(container, "[data-suggestion]")).toBeNull();
    expect(q(container, '[data-inspector-section="suggested"]')).toBeNull();
  });

  it("suggests Connect Slack and Create a routine when the host says they are missing; Hide removes one for good", async () => {
    const { container, store } = await mountBotHome({}, withSlackNotSetUpAndNoRoutines);
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    await waitFor(() => qa(panel, "[data-suggestion]").length === 2, "two suggestions");
    expect(qa(panel, "[data-suggestion]").map((c) => c.dataset.suggestion)).toEqual(["connect-slack", "create-routine"]);
    const hide = q(panel, '[data-suggestion-hide="connect-slack"]')!;
    expect(hide.getAttribute("aria-label")).toBe("Hide suggestion: Connect Slack");
    await click(hide, "Hide");
    expect(store.get().hiddenBotSuggestions).toEqual(["connect-slack"]);
    expect(qa(panel, "[data-suggestion]").map((c) => c.dataset.suggestion)).toEqual(["create-routine"]);
  });

  it("a suggestion's action opens its real flow and keeps the chat as the way back", async () => {
    const { container, store } = await mountBotHome({}, withSlackNotSetUpAndNoRoutines);
    const slack = await waitFor(() => q(container, '[data-suggestion-action="connect-slack"]'), "the Connect Slack action");
    expect(slack.textContent).toBe("Set up Slack");
    await click(slack, "Set up Slack");
    expect(store.get()).toMatchObject({ mode: "settings", settingsPath: "/settings/channels", settingsSearch: { channel: "slack" }, returnTo: { botId: "reviewer" } });
    await click(await waitFor(() => q(document.body, "[data-return-banner-back]"), "the return banner"), "Back");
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

  it("keeps connected computers apart from the bot's own running work, then Routines and Customize", async () => {
    const { container, store } = await mountBotHome();
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the inspector");
    const scope = await waitFor(() => q(panel, "[data-computers-scope]"), "the Computers note");
    expect(scope.textContent).toBe("Computers connected to GOAT. Reviewer is running 1 task, listed under Tasks.");
    expect(q(panel, "[data-bot-routines]")).not.toBeNull();
    expect(q(panel, "[data-bot-computers]")).not.toBeNull();
    await click(q(panel, "[data-inspector-customize]"), "Open bot settings");
    expect(store.get()).toMatchObject({ mode: "settings", settingsPath: "/settings/goat-bot", settingsSearch: { botId: "reviewer" }, returnTo: { botId: "reviewer" } });
  });
});

/** A host with Slack served but not set up and an empty routines list (the demo host serves neither). */
function withSlackNotSetUpAndNoRoutines(client: HostClient) {
  slackStatusStore(client, async () => ({ kind: "ready", config: null, linkedUsers: [] }));
  const real = client.command.bind(client);
  vi.spyOn(client, "command").mockImplementation(((frame: Parameters<HostClient["command"]>[0], ...rest: unknown[]) =>
    frame.type === "list_scheduled_tasks"
      ? Promise.resolve({ type: "command_result", reqId: "routines", ok: true, value: { scheduledTasks: [] } })
      : (real as (...args: unknown[]) => ReturnType<HostClient["command"]>)(frame, ...rest)) as HostClient["command"]);
}
