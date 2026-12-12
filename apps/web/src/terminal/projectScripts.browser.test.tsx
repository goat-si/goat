// P3-T project script terminals (PRD part3/sidebar.md "스크립트 실행 터미널": a project script opens as a new drawer tab), in
// Chromium on the real control and drawer over the demo host. The control is exported for P3-W's ≡ popover (coordinator
// decision 2026-11-29: export only, no mount of its own), so this test mounts it beside the thread's drawer as a thread
// page does. v1 ProjectScriptsControl runs a script in a new drawer terminal and types its command there
// (useChatTerminalActions runProjectScript); a project without scripts offers "Add action", which the host saves through
// update_project (P5-U projectScriptActions).
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { userEvent } from "vitest/browser";
import { HostClient } from "../host/client.ts";
import { demoWorld, REMOTE_SCRIPTS_MACHINE, withProjectScripts, withRefusedProjects, withRemoteProjectScripts } from "../host/demoWorld.ts";
import { FakeHost, type FakeWorld } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { useRightPanelStore } from "../rightPanelStore";
import { useTerminalUiStateStore } from "../terminalUiStateStore";
import { ThreadProjectScriptsControl } from "./ThreadProjectScriptsControl";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { V1Boundary } from "../V1Boundary";
import { V1ThreadTerminal } from "../V1ThreadTerminal";
import { threadRefOf } from "./projectScriptRun";

/** The thread's project scripts as a thread header shows them: the control in its v1 boundary and atom registry. */
function ProjectScripts({ threadId, cwd }: { readonly threadId: string; readonly cwd: string }) {
  return (
    <V1Boundary data-project-scripts="" style={{ display: "contents" }}>
      <AppAtomRegistryProvider>
        <ThreadProjectScriptsControl threadId={threadId} cwd={cwd} displayMode="toolbar" />
      </AppAtomRegistryProvider>
    </V1Boundary>
  );
}

const paints: string[] = [];
const fill = CanvasRenderingContext2D.prototype.fillText;
const cleanups: Array<() => void> = [];
beforeEach(() => {
  paints.length = 0;
  CanvasRenderingContext2D.prototype.fillText = function (text, x, y, maxWidth) {
    if (this.canvas.closest("[data-thread-terminal-drawer]")) paints.push(text);
    if (maxWidth === undefined) fill.call(this, text, x, y);
    else fill.call(this, text, x, y, maxWidth);
  };
});
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  CanvasRenderingContext2D.prototype.fillText = fill;
  localStorage.clear();
  for (const id of ["t-copy", "t-mem"]) {
    useTerminalUiStateStore.getState().removeTerminalUiState(threadRefOf(id));
    useRightPanelStore.getState().removeThread(threadRefOf(id));
  }
});

async function mount(world: FakeWorld, threadId: string) {
  const fake = new FakeHost(world, { connect: "open", now: () => "2026-11-28T15:41:00.000Z" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "project-scripts" });
  const cwd = world.threads[threadId]!.card.engine.cwd;
  const box = document.createElement("div");
  box.style.cssText = "display:flex;flex-direction:column;width:1200px;height:800px";
  document.body.append(box);
  const root = createRoot(box);
  cleanups.push(() => { root.unmount(); box.remove(); });
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <div data-scripts-row="" style={{ display: "flex", justifyContent: "flex-end" }}>
        <ProjectScripts threadId={threadId} cwd={cwd} />
      </div>
      <div style={{ flex: 1 }} />
      <V1ThreadTerminal threadId={threadId} cwd={cwd} />
    </HostProvider>,
  );
  const opens = () => fake.received.flatMap((frame) => (frame.type === "terminal_open" ? [frame] : []));
  const inputs = () => document.querySelectorAll('[data-thread-terminal-drawer] textarea[aria-label="Terminal input"]');
  const button = (name: string) => [...box.querySelectorAll<HTMLElement>("[data-project-scripts] button")]
    .find((element) => element.getAttribute("aria-label") === name) ?? null;
  return { fake, box, opens, inputs, button, painted: (text: string) => paints.some((line) => line.includes(text)) };
}

it("runs a project script in a new drawer terminal per run, remembers the last one, and the terminal moves like any other", async () => {
  const { fake, opens, inputs, button, painted } = await mount(withProjectScripts(demoWorld()), "t-copy");
  // The drawer is closed; the control offers the project's first regular script (v1 primaryProjectScript).
  await expect.poll(() => button("Run Dev server")).not.toBeNull();
  expect(inputs()).toHaveLength(0);

  // 1. Run: one terminal_open in the thread's folder at v1's script grid; the drawer opens on it; the shell shows the command.
  await userEvent.click(button("Run Dev server")!);
  await expect.poll(() => inputs().length).toBe(1);
  await expect.poll(() => painted("pnpm dev")).toBe(true);
  expect(opens().map(({ threadId, cwd, cols, rows }) => ({ threadId, cwd, cols, rows })))
    .toEqual([{ threadId: "t-copy", cwd: "~/Developer/web-dashboard", cols: 120, rows: 30 }]);

  // 2. The script menu runs another script in another new terminal (one session per run, each typed into its own).
  await userEvent.click(button("Script actions")!);
  const menuItem = () => [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((element) => element.textContent?.trim() === "Test") ?? null;
  await expect.poll(menuItem).not.toBeNull();
  await userEvent.click(menuItem()!);
  await expect.poll(() => opens().length).toBe(2);
  await expect.poll(() => painted("pnpm test")).toBe(true);
  const ids = fake.terminals.list("t-copy").map(({ terminalId }) => terminalId);
  expect(fake.received.filter((frame) => frame.type === "terminal_input").map((frame) => ("terminalId" in frame ? frame.terminalId : "")))
    .toEqual(ids);

  // 3. The primary button follows the last run script (v1 lastInvokedScriptByProjectId).
  await expect.poll(() => button("Run Test")).not.toBeNull();

  // 4. A script terminal is a drawer terminal: "Move terminal to right panel" hands the same id to a terminal tab.
  const move = document.querySelector<HTMLButtonElement>('button[aria-label="Move terminal to right panel"]');
  expect(move).not.toBeNull();
  move!.click();
  await expect.poll(() => useRightPanelStore.getState().byThreadKey).toBeTruthy();
  const tabIds = () => Object.values(useRightPanelStore.getState().byThreadKey)
    .flatMap((state) => state.surfaces.flatMap((surface) => (surface.kind === "terminal" ? surface.terminalIds : [])));
  await expect.poll(tabIds).toEqual([ids[1]]);
  expect(opens()).toHaveLength(2);
});

it("a thread without a folder runs the script in its project's root (v1 targetCwd = gitCwd ?? workspaceRoot)", async () => {
  const world = withProjectScripts(demoWorld());
  const thread = world.threads["t-copy"]!;
  thread.card = { ...thread.card, engine: { ...thread.card.engine, cwd: "" } };
  const { opens, inputs, button, painted } = await mount(world, "t-copy");
  await expect.poll(() => button("Run Dev server")).not.toBeNull();
  await userEvent.click(button("Run Dev server")!);
  await expect.poll(() => inputs().length).toBe(1);
  await expect.poll(() => painted("pnpm dev")).toBe(true);
  expect(opens().map(({ cwd }) => cwd)).toEqual(["~/Developer/web-dashboard"]);
});

it("a project without scripts offers Add action; saving stores it on the host's project and offers it to run", async () => {
  // The thread's card names api-server (start_thread sends projectId, C5-22), so the save reaches the host's update_project
  // as in v1; the editor closes and the new action shows as a Run button.
  const { fake, opens, button } = await mount(withProjectScripts(demoWorld()), "t-mem");
  await expect.poll(() => button("Add action")).not.toBeNull();
  await userEvent.click(button("Add action")!);
  await saveAction("Lint", "pnpm lint");
  await expect.poll(() => document.querySelector('[role="dialog"]')).toBeNull();
  expect(fake.received.filter((frame) => frame.type === "update_project")).toEqual([
    expect.objectContaining({ projectId: "api-server", scripts: [expect.objectContaining({ name: "Lint", command: "pnpm lint" })] }),
  ]);
  expect(fake.world.projects!.find((project) => project.id === "api-server")?.scripts.map(({ name, command }) => ({ name, command })))
    .toEqual([{ name: "Lint", command: "pnpm lint" }]);
  await expect.poll(() => button("Run Lint")).not.toBeNull();
  expect(opens()).toEqual([]);
});

it("while the host refuses projects the control shows v1's no-scripts state and a save shows the host's reason", async () => {
  const { opens, button, box } = await mount(withRefusedProjects(demoWorld()), "t-copy");
  await expect.poll(() => button("Add action")).not.toBeNull();
  expect([...box.querySelectorAll("[data-project-scripts] button")].some((element) => element.getAttribute("aria-label")?.startsWith("Run "))).toBe(false);
  await userEvent.click(button("Add action")!);
  await saveAction("Dev", "pnpm dev");
  await expect.poll(() => document.querySelector('[role="dialog"]')?.textContent ?? "").toContain("projects.json is already open in another GOAT host");
  expect(opens()).toEqual([]);
});

it("draws nothing for a thread whose project the host does not list", async () => {
  const { fake, box } = await mount(demoWorld(), "t-copy");
  // The demo world serves no projects: once the host has answered the subscription, the control still draws nothing.
  await expect.poll(() => fake.received.some((frame) => frame.type === "subscribe_projects")).toBe(true);
  await expect.poll(() => box.querySelector("[data-thread-terminal-drawer], [data-project-scripts]")).not.toBeNull();
  expect(box.querySelectorAll("[data-project-scripts] button")).toHaveLength(0);
});

it("a thread on another machine shows that machine's scripts, follows a change there and runs one in its terminal there", async () => {
  // This host's web-dashboard (same id) has Dev server and Test; Studio Mac's has Serve. Only Studio Mac's may show.
  const { fake, opens, inputs, button, box } = await mount(withRemoteProjectScripts(demoWorld()), "t-copy");
  await expect.poll(() => button("Run Serve")).not.toBeNull();
  expect(button("Run Dev server")).toBeNull();
  expect(fake.received.filter((frame) => frame.type === "subscribe_projects" && frame.machine !== undefined))
    .toEqual([expect.objectContaining({ machine: REMOTE_SCRIPTS_MACHINE })]);
  expect(box.querySelector("[data-remote-project-scripts]")).toBeNull();
  // Studio Mac's project changed: the control follows its feed.
  fake.replaceRemoteProjects(REMOTE_SCRIPTS_MACHINE.nodeId, [{
    id: "web-dashboard", title: "web-dashboard", workspaceRoot: "~/Developer/web-dashboard", defaultModelSelection: null,
    scripts: [{ id: "build", name: "Build", command: "pnpm build", icon: "build", runOnWorktreeCreate: false }],
    createdAt: "2026-11-28T09:00:00.000Z", updatedAt: "2026-11-28T09:05:00.000Z", deletedAt: null,
  }]);
  await expect.poll(() => button("Run Build")).not.toBeNull();
  expect(button("Run Serve")).toBeNull();
  // Run: the drawer terminal opens on Studio Mac (terminal_open names the thread's machine) in the thread's folder.
  await userEvent.click(button("Run Build")!);
  await expect.poll(() => inputs().length).toBe(1);
  expect(opens().map(({ threadId, cwd, machine }) => ({ threadId, cwd, machine })))
    .toEqual([{ threadId: "t-copy", cwd: "~/Developer/web-dashboard", machine: REMOTE_SCRIPTS_MACHINE }]);
});

it("changing a project on another machine is refused here and never reaches this host's project with the same id", async () => {
  const world = withRemoteProjectScripts(demoWorld());
  world.threads["t-copy"]!.card = { ...world.threads["t-copy"]!.card, projectId: "api-server" };
  const { fake, button } = await mount(world, "t-copy");
  await expect.poll(() => button("Add action")).not.toBeNull();
  await userEvent.click(button("Add action")!);
  await saveAction("Lint", "pnpm lint");
  await expect.poll(() => document.querySelector('[role="dialog"]')?.textContent ?? "")
    .toContain("Change the project actions of Studio Mac in GOAT 2 on that machine.");
  expect(fake.received.filter((frame) => frame.type === "update_project")).toEqual([]);
});

it("an older machine or an older connected host says why in one line and offers nothing to run", async () => {
  const outdated = await mount(withRemoteProjectScripts(demoWorld(), "outdated"), "t-copy");
  await expect.poll(() => outdated.box.querySelector("[data-remote-project-scripts]")?.textContent ?? "")
    .toBe("Studio Mac runs an older GOAT 2 that cannot show its projects on another machine; update it from Fleet");
  expect(outdated.box.querySelectorAll("[data-project-scripts] button")).toHaveLength(0);
  for (const cleanup of cleanups.splice(0)) cleanup();

  const hostOutdated = await mount(withRemoteProjectScripts(demoWorld(), "host-outdated"), "t-copy");
  await expect.poll(() => hostOutdated.box.querySelector("[data-remote-project-scripts]")?.textContent ?? "")
    .toBe("Update GOAT 2 on the connected host to show the project scripts of Studio Mac.");
  expect(hostOutdated.box.querySelectorAll("[data-project-scripts] button")).toHaveLength(0);
  // Nothing naming Studio Mac was sent: the older host would refuse the field.
  expect(hostOutdated.fake.received.some((frame) => frame.type === "subscribe_projects" && frame.machine !== undefined)).toBe(false);
});


async function saveAction(name: string, command: string) {
  await expect.poll(() => document.querySelector('[role="dialog"] #script-name')).not.toBeNull();
  await userEvent.fill(document.querySelector<HTMLInputElement>('[role="dialog"] #script-name')!, name);
  await userEvent.fill(document.querySelector<HTMLTextAreaElement>('[role="dialog"] #script-command')!, command);
  const save = [...document.querySelectorAll<HTMLButtonElement>('[role="dialog"] button')].find((element) => element.textContent?.trim() === "Save action")!;
  await userEvent.click(save);
}
