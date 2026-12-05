// Screen test (lane goat2_ts_composer_machine_picker): the new thread's Run on control as a person sees it, in Chromium,
// against the fake host serving a fleet of several machines (host/demoFleetMachines.ts). GOAT 1's control is
// BranchToolbarEnvironmentSelector.tsx @ 916b5ccc1b2; search, status and Recent are the owner's 2026-12-05 brief.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { userEvent } from "vitest/browser";
import { HostClient } from "../../../host/client.ts";
import { FakeHost } from "../../../host/fakeHost.ts";
import { demoWorld } from "../../../host/demoWorld.ts";
import { demoFleetSnapshot, demoMachineOptions } from "../../../host/demoFleetMachines.ts";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../host/outbox.ts";
import { loadWebLocale, setWebLocaleForTest } from "../../../i18n/index.ts";
import { NewThreadMachinePicker } from "./NewThreadMachinePicker";
import { __resetNewThreadDraftForTests, readNewThreadDraft } from "./newThreadDraft";

const cleanup: Array<() => void> = [];
beforeEach(() => { localStorage.clear(); __resetNewThreadDraftForTests(); });
afterEach(async () => {
  for (const close of cleanup.splice(0)) await act(async () => close());
  setWebLocaleForTest(null);
  __resetNewThreadDraftForTests();
  localStorage.clear();
});

async function mount() {
  const host = new FakeHost(demoWorld(), { now: () => "2026-12-05T00:00:00.000Z" });
  host.world.machineOptions = demoMachineOptions([]);
  host.showFleetSnapshot(demoFleetSnapshot());
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "machine-picker" });
  const div = document.createElement("div");
  document.body.append(div);
  const root = createRoot(div);
  await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><NewThreadMachinePicker /></HostProvider>));
  cleanup.push(() => { root.unmount(); div.remove(); client.close(); });
  return { host, div };
}

const trigger = () => document.querySelector<HTMLButtonElement>('button[data-composer-shortcut="composer.host"]');
const rows = () => Array.from(document.querySelectorAll<HTMLElement>("[data-machine-row]"));
const rowText = (key: string) => document.querySelector<HTMLElement>('[data-machine-row="' + key + '"]')?.textContent ?? null;

it("shows each machine with its status, finds one by name and runs the new thread there", async () => {
  await mount();
  await expect.poll(() => trigger()?.textContent).toBe("This machine");
  expect(trigger()!.getAttribute("aria-label")).toBe("Run on");
  // GOAT 1's composer.host control: Mod+Shift+H finds and clicks it (ChatComposer openControl).
  await userEvent.click(trigger()!);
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
    await userEvent.click(trigger()!);
    await userEvent.keyboard(name);
    await expect.poll(() => rows().length).toBe(1);
    await userEvent.keyboard("{Enter}");
    await expect.poll(() => trigger()?.textContent).toBe(label);
  }

  await userEvent.click(trigger()!);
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
  await userEvent.click(trigger()!);
  await expect.poll(() => rowText("cc-07")).toContain("과부하");
  expect(rowText("mini-node")).toContain("부하 높음");
  expect(document.querySelector<HTMLInputElement>('input[aria-label="머신 검색…"]')).not.toBeNull();
});
