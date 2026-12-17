// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { HostProvider } from "./host/HostProvider.tsx";
import type { HostClient } from "./host/client.ts";
import { demoFleetSnapshot } from "./host/demoFleetMachines.ts";
import { TerminalLauncher } from "./terminals/TerminalLauncher.tsx";
import { V1I18n } from "./i18n";
import { useHostGeneralSettings } from "./generalSettingsHost.ts";
import { DefaultMachineSection } from "./DefaultMachineSection.tsx";
import { BotWorkMachineCard } from "./settings/bot/BotWorkMachineCard.tsx";
import { CardCommandsProvider } from "./settings/bot/ui.tsx";
import { saveScopedHostSettings } from "./settings/scopedHostSettings.ts";
import type { SettingsMachineScopeContextValue } from "./settings/settingsScope.tsx";
import { __resetNewThreadDraftForTests, readNewThreadDraft } from "./newThreadDraft.ts";
import { recordLastExecutionMachine } from "./lastExecutionMachine.ts";
import { remoteBotsClient } from "./host/remoteBotsClient.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let cleanup: (() => void) | undefined;
afterEach(() => { cleanup?.(); __resetNewThreadDraftForTests(); localStorage.removeItem("goat2:last-execution-machine:v1"); });

function mount(view: ReactNode, remote = false) {
  const div = document.createElement("div");
  document.body.append(div);
  const root = createRoot(div);
  const command = vi.fn().mockResolvedValue({ ok: true });
  let updateFleet!: (value: unknown) => void;
  let settings!: (value: { defaultExecutionMachine?: string }) => void;
  const snapshot = { connection: "open", state: { cards: { local: { archivedAt: null, botId: null, effectiveCwd: "/repo", engine: {} } } } };
  const base = {
    command, getSnapshot: () => snapshot, subscribe: () => () => {}, setDocumentHidden: vi.fn(),
    watchSettings(cb: typeof settings) { settings = cb; return () => {}; },
    watchFleet(cb: (value: unknown) => void) {
      updateFleet = cb;
      cb({ snapshot: { ...demoFleetSnapshot(), home: { nodeId: "studio-node", voterCount: 1 } } });
      return () => {};
    },
    watchHostStatus(emit: (value: unknown) => void) { emit({ executionMachineDefaults: true }); return () => {}; },
    watchHostCapability(_field: string, emit: (value: boolean) => void) { emit(true); return () => {}; },
  } as unknown as HostClient;
  const client = remote ? remoteBotsClient(base, { nodeId: "mini-node", name: "Mac mini" }, vi.fn()) : base;
  const render = (node: ReactNode) => act(() => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>{node}</HostProvider>));
  cleanup = () => { act(() => root.unmount()); div.remove(); };
  render(view);
  return { div, render, command, updateFleet, frame: (value: Parameters<typeof settings>[0]) => act(() => settings(value)) };
}
async function choose(div: HTMLElement, value: string) {
  const select = div.querySelector("select")!;
  await act(async () => { select.value = value; select.dispatchEvent(new Event("change", { bubbles: true })); });
}

it("blocks launcher Enter while pending, offline or without a default folder, but allows an explicit row", () => {
  const open = vi.fn();
  const { div, frame } = mount(<TerminalLauncher variant="pane" running={[]} localName="This Mac" onOpenTerminal={vi.fn()} onOpenLocation={open} />);
  const input = div.querySelector("input")!;
  const press = (key: string) => act(() => { input.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true })); });
  press("Enter");
  expect(open).not.toHaveBeenCalled();
  frame({ defaultExecutionMachine: "hub" });
  expect(div.textContent).toContain("New thread on Mac Studio");
  press("Enter");
  expect(open).not.toHaveBeenCalled();
  frame({ defaultExecutionMachine: "lidge" });
  expect(div.textContent).toContain("lidge is offline.");
  press("Enter");
  expect(open).not.toHaveBeenCalled();
  press("ArrowDown");
  expect(document.activeElement?.getAttribute("data-launcher-location")).toBe("/repo");
  act(() => (document.activeElement as HTMLButtonElement).click());
  expect(open).toHaveBeenCalledTimes(1);
});

it("requires the destination key, waits for readback, and resets to Last used", async () => {
  function General() { return <V1I18n><DefaultMachineSection host={useHostGeneralSettings()} /></V1I18n>; }
  const { div, frame, command } = mount(<General />);
  frame({});
  expect(div.textContent).toContain("to choose a default machine.");
  expect(div.querySelector("select")?.disabled).toBe(true);
  frame({ defaultExecutionMachine: "last" });
  await choose(div, "hub");
  expect(command).toHaveBeenCalledWith({ type: "update_settings", defaultExecutionMachine: "hub" });
  expect(div.querySelector("select")?.value).toBe("last");
  frame({ defaultExecutionMachine: "hub" });
  expect(div.querySelector("select")?.value).toBe("hub");
  await act(async () => div.querySelector<HTMLButtonElement>('button[aria-label="Reset Default machine to default"]')!.click());
  expect(command).toHaveBeenLastCalledWith({ type: "update_settings", defaultExecutionMachine: "last" });
  const scope = { scope: { kind: "all", onlineMachines: [{ isLocal: true }] } } as unknown as SettingsMachineScopeContextValue;
  expect((await saveScopedHostSettings({ command }, scope, { defaultExecutionMachine: "hub" })).ok).toBe(false);
  expect(command).toHaveBeenCalledTimes(2);
});

it("sets and clears the bot's work machine on its scoped host and reports ignored writes", async () => {
  const view = (value?: string) => <CardCommandsProvider><BotWorkMachineCard botId="pilot" value={value} editable machineName="Mac mini" /></CardCommandsProvider>;
  const { div, render, command } = mount(view(), true);
  command.mockResolvedValueOnce({ ok: true, value: { bot: { botId: "pilot" } } });
  await choose(div, "studio-node");
  expect(command).toHaveBeenCalledWith(expect.objectContaining({ type: "update_bot", botId: "pilot", defaultWorkMachineId: "studio-node", machine: { nodeId: "mini-node", name: "Mac mini" } }));
  expect(div.textContent).toContain("Update Mac mini to choose a default machine.");
  render(view("studio-node"));
  command.mockResolvedValueOnce({ ok: true, value: { bot: { botId: "pilot" } } });
  await choose(div, "");
  expect(command).toHaveBeenLastCalledWith(expect.objectContaining({ defaultWorkMachineId: null }));
  expect(div.querySelector('[role="alert"]')).toBeNull();
});

it("starts a new thread explicitly on the last successful machine when it has no terminal folder", () => {
  localStorage.setItem("goat2:last-execution-machine:v1", "mini-node");
  const { div, frame } = mount(<TerminalLauncher variant="popover" running={[]} localName="This Mac" onOpenTerminal={vi.fn()} onOpenLocation={vi.fn()} />);
  frame({});
  const first = div.querySelector<HTMLButtonElement>("[data-launcher-item]")!;
  expect(first.textContent).toBe("New thread on Mac mini");
  act(() => first.click());
  expect(readNewThreadDraft()).toMatchObject({ intent: "explicit", blocked: null, machine: { nodeId: "mini-node" } });
});

it("updates a mounted launcher on successful work and never uses a stale local shortcut", () => {
  const open = vi.fn();
  const { div, frame } = mount(<TerminalLauncher variant="pane" running={[]} localName="This Mac" onOpenTerminal={vi.fn()} onOpenLocation={open} />);
  frame({ defaultExecutionMachine: "last" });
  act(() => recordLastExecutionMachine("mini-node"));
  expect(div.textContent).toContain("New thread on Mac mini");
  act(() => recordLastExecutionMachine(null));
  expect(div.textContent).not.toContain("New thread on Mac mini");
});

it("keeps a chosen terminal machine when the default recovers and blocks if that choice disappears", async () => {
  const open = vi.fn();
  const { div, frame, updateFleet } = mount(<TerminalLauncher variant="pane" running={[]} localName="This Mac" onOpenTerminal={vi.fn()} onOpenLocation={open} />);
  frame({ defaultExecutionMachine: "lidge" });
  act(() => Array.from(div.querySelectorAll("button")).find(button => button.textContent === "Choose machine")!.click());
  await choose(div, "studio-node");
  frame({ defaultExecutionMachine: "last" });
  expect(div.textContent).toContain("New thread on Mac Studio");
  act(() => updateFleet({ snapshot: { machines: [] } }));
  act(() => { div.querySelector("input")!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
  expect(open).not.toHaveBeenCalled();
  expect(div.textContent).toContain("Mac Studio is no longer in your fleet.");
});
