// Screen test (lane RP, owner P0 2026-12-07): Add project while New chat runs on another machine, in Chromium, with the
// real hero, Run on control and command palette against the fake host's fleet (host/demoFleetMachines.ts). Before the
// fix the palette opened this machine's sources (Local folder, Git URL) with no machine named, and adding there moved
// the draft back to This machine; now the palette works on the Run on machine and says in place what it cannot do.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { userEvent } from "vitest/browser";
import { HostClient } from "../../../../host/client.ts";
import { FakeHost } from "../../../../host/fakeHost.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { demoFleetSnapshot, demoLocalProjects, demoMachineOptions } from "../../../../host/demoFleetMachines.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import { NewThreadHero } from "../NewThreadHero";
import { NewThreadToolbar } from "../NewThreadToolbar";
import { __resetNewThreadDraftForTests, readNewThreadDraft, setGoat2HostProjects } from "../newThreadDraft";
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

async function mount(newChatOpen = true) {
  setGoat2HostProjects(demoLocalProjects());
  const host = new FakeHost(demoWorld(), { now: () => "2026-12-07T00:00:00.000Z" });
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
      <V1CommandPalette
        browse={async () => ({ error: { message: "not in this test" } })}
        openProjectFolder={async () => ({ error: "not in this test" })}
        cards={() => ({})}
        openThread={() => {}}
        openNewThread={() => {}}
        openBot={() => {}}
        projectsUnavailable={() => null}
        searcher={null}
        connected
        bots={[]}
        isNewChatOpen={() => newChatOpen}
      />
    </HostProvider>,
  ));
  cleanup.push(() => { root.unmount(); div.remove(); client.close(); });
  return { host };
}

const trigger = () => document.querySelector<HTMLButtonElement>('button[data-composer-shortcut="composer.host"]');
const palette = () => document.querySelector<HTMLElement>('[data-testid="command-palette"]');
const paletteOptions = () => Array.from(palette()?.querySelectorAll<HTMLElement>('[role="option"]') ?? []).map((el) => el.textContent ?? "");

async function runOn(name: string, label: string) {
  await expect.poll(() => trigger()?.textContent).toBe("This machine");
  await userEvent.click(trigger()!);
  await expect.poll(() => document.activeElement instanceof HTMLInputElement).toBe(true);
  await userEvent.keyboard(name);
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => trigger()?.textContent).toBe(label);
}

async function clickAddProjectRow() {
  await userEvent.click(document.querySelector<HTMLElement>("[data-draft-project-trigger]")!);
  const row = () => Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find((el) => el.textContent === "Add project") ?? null;
  await expect.poll(row).not.toBeNull();
  await userEvent.click(row()!);
}

it("Add project on a machine without projects stays on that machine and says why in place", async () => {
  const { host } = await mount();
  await runOn("cc-07", "cc-07");
  await clickAddProjectRow();
  await expect.poll(() => palette()?.querySelector('[role="alert"]')?.textContent ?? null).toContain("cc-07");
  expect(paletteOptions().some((text) => text.includes("Local folder"))).toBe(false);
  await userEvent.keyboard("{Escape}");
  await expect.poll(() => palette()).toBeNull();
  expect(readNewThreadDraft().machine?.nodeId).toBe("cc-07");
  expect(trigger()?.textContent).toBe("cc-07");
  // Nothing was asked of this machine's host for a project.
  expect(host.received.filter((f) => ["browse_directory", "open_project_folder", "create_project", "clone_project"].includes(f.type))).toEqual([]);
});

it("Add project with This machine in Run on opens this machine's sources", async () => {
  await mount();
  await expect.poll(() => trigger()?.textContent).toBe("This machine");
  await clickAddProjectRow();
  await expect.poll(() => paletteOptions().some((text) => text.includes("Local folder"))).toBe(true);
  expect(palette()?.querySelector('[role="alert"]')).toBeNull();
});
