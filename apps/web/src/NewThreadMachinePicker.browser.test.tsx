// Screen test (lane goat2_ts_composer_machine_picker): the new thread's Run on control as a person sees it, in Chromium,
// against the fake host serving a fleet of several machines (host/demoFleetMachines.ts). GOAT 1's control is
// BranchToolbarEnvironmentSelector.tsx @ 916b5ccc1b2; search, status and Recent are the owner's 2026-12-05 brief.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { userEvent } from "vitest/browser";
import { HostClient } from "./host/client.ts";
import { FakeHost } from "./host/fakeHost.ts";
import { demoWorld } from "./host/demoWorld.ts";
import { demoFleetSnapshot, demoLocalProjects, demoMachineOptions } from "./host/demoFleetMachines.ts";
import { HostProvider } from "./host/HostProvider.tsx";
import { memoryStorage } from "./host/outbox.ts";
import { loadWebLocale, setWebLocaleForTest } from "./i18n/index.ts";
import { NewThreadMachinePicker } from "./NewThreadMachinePicker";
import { NewThreadHero } from "./NewThreadHero";
import { NewThreadToolbar } from "./NewThreadToolbar";
import { ProjectId } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { __resetKeybindingsForTests, upsertLocalKeybindingRule } from "./keybindingsStore";
import { dispatchDailyShortcut } from "./ui-state/v1ShortcutsDispatch";
import { DEFAULT_UI } from "./ui-state/uiState";
import { __resetNewThreadDraftForTests, newThreadProject, readNewThreadDraft, setGoat2HostProjects, targetNewThread } from "./newThreadDraft";

const cleanup: Array<() => void> = [];
beforeEach(() => { localStorage.clear(); __resetNewThreadDraftForTests(); });
afterEach(async () => {
  for (const close of cleanup.splice(0)) await act(async () => close());
  setWebLocaleForTest(null);
  __resetNewThreadDraftForTests();
  __resetKeybindingsForTests();
  localStorage.clear();
});

it("cycles available machines with a user-assigned shortcut and wraps", async () => {
  expect(upsertLocalKeybindingRule({ command: "composer.cycleHost", key: "mod+alt+h" }).ok).toBe(true);
  await mount();
  await expect.poll(() => trigger()?.textContent).toBe("This machine");
  const onKey = (event: KeyboardEvent) => dispatchDailyShortcut(event, {
    state: { ui: { ...DEFAULT_UI, mode: "threads", threadId: null }, rows: [], main: null, bot: null, cards: {}, projects: [] },
    client: {} as never, setUi: () => {}, toggleSidebar: () => {}, platform: "Linux", confirmDialogActive: false,
  });
  window.addEventListener("keydown", onKey);
  cleanup.push(() => window.removeEventListener("keydown", onKey));
  for (const label of ["cc-01", "cc-07", "Mac mini", "Mac Studio", "This machine"]) {
    await userEvent.keyboard("{Control>}{Alt>}h{/Alt}{/Control}");
    await expect.poll(() => trigger()?.textContent).toBe(label);
  }
});

async function mount(toolbar = false) {
  const host = new FakeHost(demoWorld(), { now: () => "2026-12-05T00:00:00.000Z" });
  host.world.machineOptions = demoMachineOptions([]);
  host.showFleetSnapshot(demoFleetSnapshot());
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "machine-picker" });
  const div = document.createElement("div");
  document.body.append(div);
  const root = createRoot(div);
  await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>{toolbar ? <NewThreadToolbar /> : <NewThreadMachinePicker />}</HostProvider>));
  cleanup.push(() => { root.unmount(); div.remove(); client.close(); });
  return { host, div, client };
}

const trigger = () => document.querySelector<HTMLButtonElement>('button[data-composer-shortcut="composer.host"]');
/** Opens the list and waits until its search field has focus: the combobox moves focus there a frame after the click,
 * and keys typed before that go to the trigger (CI run 47516700030 kept only the last letter of "lidge"). */
async function openList() {
  await userEvent.click(trigger()!);
  await expect.poll(() => document.activeElement?.closest("[data-slot=combobox-input]") !== null && document.activeElement instanceof HTMLInputElement).toBe(true);
}
const rows = () => Array.from(document.querySelectorAll<HTMLElement>("[data-machine-row]"));
/** The row's name and status line (its project line is checked on its own). */
const rowText = (key: string) => {
  const lines = document.querySelector<HTMLElement>('[data-machine-row="' + key + '"] [data-machine-row-text]')?.children;
  return lines ? (lines[0]?.textContent ?? "") + (lines[1]?.textContent ?? "") : null;
};

it("shows each machine with its status, finds one by name and runs the new thread there", async () => {
  await mount();
  await expect.poll(() => trigger()?.textContent).toBe("This machine");
  expect(trigger()!.getAttribute("aria-label")).toBe("Run on");
  // GOAT 1's composer.host control: Mod+Shift+H finds and clicks it (ChatComposer openControl).
  await openList();
  await expect.poll(() => rows().length).toBe(7);
  expect(rowText("this-machine")).toBe("This machineOnline · 1 running");
  expect(rowText("studio-node")).toBe("Mac StudioOnline · 3 running");
  expect(rowText("mini-node")).toBe("Mac miniUnder load");
  expect(rowText("cc-01")).toBe("cc-01Online · Needs you: 2 · 1 running");
  expect(rowText("cc-07")).toBe("cc-07Overloaded · 4 running · 2 waiting to start");
  expect(rowText("lidge")).toBe("lidgeOffline");
  expect(rowText("air")).toBe("MacBook AirSwitched off");
  // Reachable machines first, by name; the ones that cannot take a thread are listed last and cannot be picked.
  expect(rows().map((row) => row.dataset.machineRow)).toEqual(["this-machine", "cc-01", "cc-07", "mini-node", "studio-node", "lidge", "air"]);
  expect(rows().filter((row) => row.hasAttribute("data-disabled")).map((row) => row.dataset.machineRow)).toEqual(["lidge", "air"]);

  await userEvent.keyboard("mini");
  await expect.poll(() => rows().map((row) => row.dataset.machineRow)).toEqual(["mini-node"]);
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => trigger()?.textContent).toBe("Mac mini");
  expect(readNewThreadDraft().machine).toEqual({ nodeId: "mini-node", name: "Mac mini" });
  await expect.poll(() => readNewThreadDraft().hostProjects.map((p) => p.id)).toEqual(["site"]);
});

it("keeps recent picks at the top and never switches to a machine that is offline", async () => {
  await mount();
  await expect.poll(() => trigger()).not.toBeNull();
  // Picked from the keyboard: search, then Enter (e2e/composer-machine-picker.spec.ts picks with the mouse).
  for (const [name, label] of [["studio", "Mac Studio"], ["cc-01", "cc-01"]] as const) {
    await openList();
    await userEvent.keyboard(name);
    await expect.poll(() => rows().length).toBe(1);
    await userEvent.keyboard("{Enter}");
    await expect.poll(() => trigger()?.textContent).toBe(label);
  }

  await openList();
  await expect.poll(() => document.body.textContent).toContain("Recent");
  const groups = Array.from(document.querySelectorAll<HTMLElement>('[role="group"]'));
  expect(groups).toHaveLength(2);
  expect(groups[0]!.textContent).toMatch(/^Recent/);
  expect(Array.from(groups[0]!.querySelectorAll<HTMLElement>("[data-machine-row]")).map((row) => row.dataset.machineRow)).toEqual(["cc-01", "studio-node"]);

  await userEvent.keyboard("lidge");
  await expect.poll(() => rows().map((row) => row.dataset.machineRow)).toEqual(["lidge"]);
  expect(rows()[0]!.hasAttribute("data-disabled")).toBe(true);
  await userEvent.keyboard("{ArrowDown}{Enter}");
  expect(trigger()?.textContent).toBe("cc-01");
  expect(readNewThreadDraft().machine?.nodeId).toBe("cc-01");
});

it("reads the status in the person's language", async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  await mount();
  await expect.poll(() => trigger()?.getAttribute("aria-label")).toBe("실행 위치");
  await openList();
  await expect.poll(() => rowText("cc-07")).toContain("과부하");
  expect(rowText("mini-node")).toContain("부하 높음");
  expect(document.querySelector<HTMLInputElement>('input[aria-label="머신 또는 프로젝트 검색…"]')).not.toBeNull();
});

it("lists each machine's projects, finds a machine by project and keeps the project on the machine picked", async () => {
  setGoat2HostProjects(demoLocalProjects());
  targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("goat") });
  await mount();
  await expect.poll(() => trigger()).not.toBeNull();
  await openList();
  const projectsLine = (key: string) => document.querySelector<HTMLElement>('[data-machine-row="' + key + '"] [data-machine-projects]')?.textContent ?? null;
  await expect.poll(() => projectsLine("studio-node")).toBe("goat, remote-api");
  expect(projectsLine("this-machine")).toBe("goat, notes");
  await expect.poll(() => projectsLine("mini-node")).toBe("site");
  await expect.poll(() => projectsLine("cc-07")).toBe("No projects");
  // A machine that cannot take a thread is not asked and shows no project line.
  expect(projectsLine("lidge")).toBeNull();

  // Machines without goat clearly indicate it before you click; machines with goat do not.
  const absenceText = (key: string) => document.querySelector<HTMLElement>('[data-machine-row="' + key + '"] [data-machine-project-absence]')?.textContent ?? null;
  await expect.poll(() => absenceText("mini-node")).toBe("Starts without goat");
  await expect.poll(() => absenceText("cc-07")).toBe("Starts without goat");
  expect(absenceText("studio-node")).toBeNull();
  expect(absenceText("cc-01")).toBeNull();

  await userEvent.keyboard("remote-api");
  await expect.poll(() => rows().map((row) => row.dataset.machineRow)).toEqual(["studio-node"]);

  // cc-01 has the same goat repository in another folder: the new thread stays in goat there.
  await userEvent.clear(document.activeElement as HTMLInputElement);
  await userEvent.keyboard("cc-01");
  await expect.poll(() => rows().map((row) => row.dataset.machineRow)).toEqual(["cc-01"]);
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => newThreadProject().workspaceRoot).toBe("/home/ubuntu/goat");
  expect(readNewThreadDraft().machine?.nodeId).toBe("cc-01");

  // Mac mini has no goat: the draft there starts without a project; back on this machine it is goat again.
  await openList();
  await userEvent.keyboard("mini");
  await expect.poll(() => rows().map((row) => row.dataset.machineRow)).toEqual(["mini-node"]);
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => readNewThreadDraft().hostProjects.map((p) => p.id)).toEqual(["site"]);
  expect(newThreadProject().title).toBe("No project");
  await openList();
  await userEvent.keyboard("This machine");
  await expect.poll(() => rows().map((row) => row.dataset.machineRow)).toEqual(["this-machine"]);
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => readNewThreadDraft().machine).toBeNull();
  expect(newThreadProject().workspaceRoot).toBe("/Users/jun/code/goat");
});

it("renders v1 DraftHeroHeadline and styled Workspace control across remote project and worktree switches in Chromium", async () => {
  setGoat2HostProjects(demoLocalProjects());
  targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make("goat") });
  const host = new FakeHost(demoWorld(), { now: () => "2026-12-05T00:00:00.000Z" });
  host.world.machineOptions = demoMachineOptions([]);
  host.showFleetSnapshot(demoFleetSnapshot());
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "machine-picker" });
  const div = document.createElement("div");
  document.body.append(div);
  const root = createRoot(div);
  await act(async () => root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <NewThreadHero />
      <NewThreadToolbar />
    </HostProvider>,
  ));
  cleanup.push(() => { root.unmount(); div.remove(); client.close(); });

  await expect.poll(() => trigger()?.textContent).toBe("This machine");
  await openList();
  await userEvent.keyboard("studio");
  await expect.poll(() => rows().map((row) => row.dataset.machineRow)).toEqual(["studio-node"]);
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => trigger()?.textContent).toBe("Mac Studio");
  await expect.poll(() => document.querySelector<HTMLElement>("[data-draft-project-trigger]")?.textContent).toContain("goat");
  expect(document.querySelector('select[aria-label="Project"]')).toBeNull();
  expect(document.querySelector('select[aria-label="Workspace"]')).toBeNull();

  // Open styled v1 Workspace menu on Mac Studio (goat is in worktreeProjectIds) and switch to New worktree.
  await expect.poll(() => document.querySelector<HTMLButtonElement>('button[aria-label="Workspace"]')?.textContent).toContain("Local");
  const workspaceBtn = document.querySelector<HTMLButtonElement>('button[aria-label="Workspace"]')!;
  await userEvent.click(workspaceBtn);
  const findNewWorktreeItem = () =>
    Array.from(document.querySelectorAll<HTMLElement>('[role="menuitemradio"]')).find((el) => el.textContent?.includes("New worktree")) ?? null;
  await expect.poll(findNewWorktreeItem).not.toBeNull();
  await userEvent.click(findNewWorktreeItem()!);
  await expect.poll(() => workspaceBtn.textContent).toContain("New worktree");

  // Switch project on Mac Studio to non-git remote-api through v1's styled DraftHeroHeadline combobox: stays on Mac Studio and hides Workspace.
  await userEvent.click(document.querySelector<HTMLElement>("[data-draft-project-trigger]")!);
  const remoteApiOption = await expect.poll(() =>
    Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find((el) => el.textContent?.includes("remote-api")) ?? null,
  ).not.toBeNull().then(() =>
    Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find((el) => el.textContent?.includes("remote-api"))!,
  );
  await userEvent.click(remoteApiOption);
  await expect.poll(() => document.querySelector<HTMLElement>("[data-draft-project-trigger]")?.textContent).toContain("remote-api");
  expect(readNewThreadDraft().machine?.nodeId).toBe("studio-node");
  await expect.poll(() => document.querySelector('button[aria-label="Workspace"]')).toBeNull();
});

it("#5517 Bug 3: newly joined online idle peer (cached=true, link.phase=idle) is live, auto-dials open_machine, and holds focus interest on select", async () => {
  const host = new FakeHost(demoWorld(), { now: () => "2026-12-12T00:00:00.000Z" });
  host.world.machineOptions = demoMachineOptions([]);
  const snap = demoFleetSnapshot();
  const idlePeer = {
    status: {
      machine: { nodeId: "friend-mac", name: "Friend Mac" },
      state: "online" as const,
      link: { phase: "idle" as const },
      path: "relay" as const,
    },
    cached: true,
  };
  host.showFleetSnapshot({ ...snap, machines: [...snap.machines, idlePeer] });
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "machine-picker" });
  const div = document.createElement("div");
  document.body.append(div);
  const root = createRoot(div);
  await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><NewThreadMachinePicker /></HostProvider>));
  cleanup.push(() => { root.unmount(); div.remove(); client.close(); });

  await expect.poll(() => trigger()?.textContent).toBe("This machine");
  await openList();
  await expect.poll(() => document.querySelector<HTMLElement>('[data-machine-row="friend-mac"]')).not.toBeNull();
  const friendRow = document.querySelector<HTMLElement>('[data-machine-row="friend-mac"]')!;
  // Must NOT be grayed out / disabled or stuck showing "Last known".
  expect(friendRow.hasAttribute("data-disabled")).toBe(false);
  expect(rowText("friend-mac")).toContain("Online");
  expect(rowText("friend-mac")).not.toContain("Last known");
  // Opening the picker auto-dials open_machine for the idle online peer.
  await expect.poll(() => host.received.some((f) => f.type === "open_machine" && (f as { machine?: { nodeId: string } }).machine?.nodeId === "friend-mac")).toBe(true);

  await userEvent.click(friendRow);
  await expect.poll(() => trigger()?.textContent).toBe("Friend Mac");
  expect(trigger()?.getAttribute("data-machine-remote")).toBe("true");
  await expect.poll(() => host.received.some((f) => f.type === "set_machine_interest" && (f as { machine?: { nodeId: string }; level?: string }).machine?.nodeId === "friend-mac" && (f as { level?: string }).level === "focus")).toBe(true);
});

it("selects an online peer with cached counters and requests its new-thread options", async () => {
  const { host } = await mount();
  const fleet = demoFleetSnapshot();
  host.showFleetSnapshot({
    ...fleet,
    machines: fleet.machines.map((machine) =>
      machine.status.machine.nodeId === "studio-node" ? { ...machine, cached: true } : machine,
    ),
  });

  await openList();
  const studio = () => document.querySelector<HTMLElement>('[data-machine-row="studio-node"]');
  await expect.poll(() => rowText("studio-node")).toBe("Mac StudioOnline");
  expect(studio()?.hasAttribute("data-disabled")).toBe(false);
  await userEvent.click(studio()!);
  await expect.poll(() => readNewThreadDraft().machine?.nodeId).toBe("studio-node");
  await expect.poll(() => host.received).toContainEqual(
    expect.objectContaining({ type: "get_machine_new_thread_options", machine: expect.objectContaining({ nodeId: "studio-node" }) }),
  );
});

it("blocks new work for an offline default until a person picks here or opens Run on", async () => {
  const { client, div } = await mount(true);
  await client.command({ type: "update_settings", defaultExecutionMachine: "lidge" });
  await expect.poll(() => div.textContent).toContain("lidge is offline.");
  expect(readNewThreadDraft().blocked?.kind).toBe("unavailable");
  const action = (label: string) => Array.from(div.querySelectorAll("button")).find(b => b.textContent === label)!;
  await userEvent.click(action("Choose machine"));
  await expect.poll(() => rows().length).toBe(7);
  await userEvent.keyboard("{Escape}");
  await userEvent.click(action("Use this machine"));
  await client.command({ type: "update_settings", defaultExecutionMachine: "studio-node" });
  expect(readNewThreadDraft()).toMatchObject({ machine: null, intent: "explicit", blocked: null });
});

it("keeps a deliberate re-selection of this machine when the host default changes", async () => {
  const { client } = await mount(true);
  await expect.poll(() => readNewThreadDraft().blocked).toBeNull();
  await openList();
  await userEvent.click(document.querySelector<HTMLElement>('[data-machine-row="this-machine"]')!);
  await expect.poll(() => readNewThreadDraft().intent).toBe("explicit");
  await client.command({ type: "update_settings", defaultExecutionMachine: "studio-node" });
  expect(readNewThreadDraft().machine).toBeNull();
});
