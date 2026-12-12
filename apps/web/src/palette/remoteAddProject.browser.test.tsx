// Screen test (lane RP, owner P0 2026-12-07): Add project while New chat runs on another machine, in Chromium, with the
// real hero, Run on control and command palette against the fake host's fleet (host/demoFleetMachines.ts). Before the
// fix the palette opened this machine's sources with no machine named, and adding there moved the draft back to This
// machine. Now the palette opens the Run on machine's sources, browses and adds its folders there, and New chat stays on
// that machine with the project selected; a machine on an older GOAT 2 says so in place.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { userEvent } from "vitest/browser";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { demoFleetSnapshot, demoLocalProjects, demoMachineBrowse, demoMachineOptions } from "../host/demoFleetMachines.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { NewThreadHero } from "../NewThreadHero";
import { NewThreadToolbar } from "../NewThreadToolbar";
import { __resetNewThreadDraftForTests, newThreadProject, readNewThreadDraft, setGoat2HostProjects } from "../newThreadDraft";
import { openPaletteProject } from "./openPaletteProject";
import { clearPalettePortStateForTests } from "./palettePort";
import { V1CommandPalette } from "./V1CommandPalette";

const cleanup: Array<() => void> = [];
beforeEach(() => { localStorage.clear(); __resetNewThreadDraftForTests(); });
afterEach(async () => {
  for (const close of cleanup.splice(0)) await act(async () => close());
  clearPalettePortStateForTests();
  __resetNewThreadDraftForTests();
  localStorage.clear();
});

async function mount() {
  setGoat2HostProjects(demoLocalProjects());
  const host = new FakeHost(demoWorld(), { now: () => "2026-12-07T00:00:00.000Z" });
  host.world.machineOptions = demoMachineOptions([]);
  host.world.machineBrowse = demoMachineBrowse();
  host.showFleetSnapshot(demoFleetSnapshot());
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "machine-picker" });
  const div = document.createElement("div");
  document.body.append(div);
  const root = createRoot(div);
  await act(async () => root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <NewThreadHero />
      <NewThreadToolbar />
      <V1CommandPalette
        browse={async (partialPath, cwd, machine) => {
          const r = await client.command({ type: "browse_directory", partialPath, ...(cwd ? { cwd } : {}), ...(machine ? { machine } : {}) });
          return (r.ok ? r.value?.directoryBrowse : undefined) ?? { error: r.error ?? { message: "refused" } };
        }}
        openProjectFolder={(root, options, machine) => openPaletteProject(client, root, options, machine)}
        cards={() => ({})}
        openThread={() => {}}
        openNewThread={() => {}}
        openBot={() => {}}
        projectsUnavailable={() => null}
        searcher={null}
        connected
        bots={[]}
        isNewChatOpen={() => true}
      />
    </HostProvider>,
  ));
  cleanup.push(() => { root.unmount(); div.remove(); client.close(); });
  return { host };
}

const trigger = () => document.querySelector<HTMLButtonElement>('button[data-composer-shortcut="composer.host"]');
const palette = () => document.querySelector<HTMLElement>('[data-testid="command-palette"]');
const options = () => Array.from(palette()?.querySelectorAll<HTMLElement>('[role="option"]') ?? []);
const option = (text: string) => options().find((el) => el.textContent?.includes(text)) ?? null;

async function runOn(name: string, label: string) {
  await expect.poll(() => trigger()?.textContent).toBe("This machine");
  await userEvent.click(trigger()!);
  await expect.poll(() => document.activeElement instanceof HTMLInputElement).toBe(true);
  await userEvent.keyboard(name);
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => trigger()?.textContent).toBe(label);
  // The machine's own new-thread options (and whether it takes Add project) arrive with the pick.
  await expect.poll(() => readNewThreadDraft().remoteAddProject).not.toBeNull();
}

async function clickAddProjectRow() {
  await userEvent.click(document.querySelector<HTMLElement>("[data-draft-project-trigger]")!);
  const row = () => Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find((el) => el.textContent === "Add project") ?? null;
  await expect.poll(row).not.toBeNull();
  await userEvent.click(row()!);
}

it("adds a folder of the Run on machine there and keeps New chat on that machine in the new project", async () => {
  const { host } = await mount();
  await runOn("cc-07", "cc-07");
  await clickAddProjectRow();
  await expect.poll(() => palette()?.textContent ?? "").toContain("Add project on cc-07");
  expect(option("Git URL")).toBeNull();
  await userEvent.click(option("Local folder")!);
  // The palette remounts its input as the path changes: look it up again for each step.
  const input = () => palette()!.querySelector<HTMLInputElement>("input")!;
  await userEvent.fill(input(), "~/Developer/");
  await expect.poll(() => option("api") !== null).toBe(true);
  await userEvent.fill(input(), "~/Developer/api/");
  const add = () => Array.from(palette()?.querySelectorAll<HTMLButtonElement>("button") ?? []).find((b) => /^(Create & )?Add/.test(b.textContent ?? "")) ?? null;
  await expect.poll(add).not.toBeNull();
  await userEvent.click(add()!);
  await expect.poll(() => palette()).toBeNull();
  expect(readNewThreadDraft().machine?.nodeId).toBe("cc-07");
  expect(trigger()?.textContent).toBe("cc-07");
  expect(newThreadProject().workspaceRoot).toBe("/home/ubuntu/Developer/api");
  const projectFrames = host.received.filter((f) => ["browse_directory", "open_project_folder", "create_project"].includes(f.type));
  expect(projectFrames.length).toBeGreaterThan(0);
  // Every one of them went to cc-07; nothing was asked of this machine's host for a project.
  expect(projectFrames.every((f) => (f as { machine?: { nodeId: string } }).machine?.nodeId === "cc-07")).toBe(true);
});

it("says in place that a machine on an older GOAT 2 cannot add a project from here", async () => {
  const { host } = await mount();
  await runOn("mini", "Mac mini");
  await clickAddProjectRow();
  await expect.poll(() => palette()?.querySelector('[role="alert"]')?.textContent ?? null).toContain("Mac mini runs an older GOAT 2");
  expect(option("Local folder")).toBeNull();
  await userEvent.keyboard("{Escape}");
  await expect.poll(() => palette()).toBeNull();
  expect(readNewThreadDraft().machine?.nodeId).toBe("mini-node");
  expect(host.received.filter((f) => ["browse_directory", "open_project_folder", "create_project", "clone_project"].includes(f.type))).toEqual([]);
});

it("Add project with This machine in Run on opens this machine's sources", async () => {
  await mount();
  await expect.poll(() => trigger()?.textContent).toBe("This machine");
  await clickAddProjectRow();
  await expect.poll(() => option("Local folder") !== null).toBe(true);
  expect(option("Git URL")).not.toBeNull();
  expect(palette()?.querySelector('[role="alert"]')).toBeNull();
});

it("shows Choose a machine when Add project opens outside New chat and lands in New chat on the chosen remote machine", async () => {
  setGoat2HostProjects(demoLocalProjects());
  const host = new FakeHost(demoWorld(), { now: () => "2026-12-12T00:00:00.000Z" });
  host.world.machineOptions = demoMachineOptions([]);
  host.world.machineBrowse = demoMachineBrowse();
  host.showFleetSnapshot(demoFleetSnapshot());
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "machine-picker" });
  let openedNewThread = 0;
  const div = document.createElement("div");
  document.body.append(div);
  const root = createRoot(div);
  await act(async () => root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <V1CommandPalette
        browse={async (partialPath, cwd, machine) => {
          const r = await client.command({ type: "browse_directory", partialPath, ...(cwd ? { cwd } : {}), ...(machine ? { machine } : {}) });
          return (r.ok ? r.value?.directoryBrowse : undefined) ?? { error: r.error ?? { message: "refused" } };
        }}
        openProjectFolder={(r, opts, machine) => openPaletteProject(client, r, opts, machine)}
        cards={() => ({})}
        openThread={() => {}}
        openNewThread={() => { openedNewThread += 1; }}
        openBot={() => {}}
        projectsUnavailable={() => null}
        searcher={null}
        connected
        bots={[]}
        isNewChatOpen={() => false}
      />
    </HostProvider>,
  ));
  cleanup.push(() => { root.unmount(); div.remove(); client.close(); });

  const { openCommandPalette } = await import("../commandPaletteBus");
  await act(async () => openCommandPalette({ open: "add-project" }));
  await expect.poll(() => palette()?.textContent ?? "").toContain("Choose a machine");
  await expect.poll(() => option("cc-07") !== null).toBe(true);
  await userEvent.click(option("cc-07")!);
  await expect.poll(() => palette()?.textContent ?? "").toContain("Add project on cc-07");
  await userEvent.click(option("Local folder")!);
  const input = () => palette()!.querySelector<HTMLInputElement>("input")!;
  await userEvent.fill(input(), "~/Developer/api/");
  const add = () => Array.from(palette()?.querySelectorAll<HTMLButtonElement>("button") ?? []).find((b) => /^(Create & )?Add/.test(b.textContent ?? "")) ?? null;
  await expect.poll(add).not.toBeNull();
  await userEvent.click(add()!);
  await expect.poll(() => palette()).toBeNull();
  expect(openedNewThread).toBeGreaterThan(0);
  expect(readNewThreadDraft().machine?.nodeId).toBe("cc-07");
  expect(newThreadProject().workspaceRoot).toBe("/home/ubuntu/Developer/api");
});

it("offers 'Add project on another machine…' right inside New chat's This machine sources", async () => {
  await mount();
  await expect.poll(() => trigger()?.textContent).toBe("This machine");
  await clickAddProjectRow();
  await expect.poll(() => option("Add project on another machine") !== null).toBe(true);
  await userEvent.click(option("Add project on another machine")!);
  await expect.poll(() => palette()?.textContent ?? "").toContain("Choose a machine");
  await expect.poll(() => option("cc-07") !== null).toBe(true);
  await userEvent.click(option("cc-07")!);
  await expect.poll(() => palette()?.textContent ?? "").toContain("Add project on cc-07");
});
