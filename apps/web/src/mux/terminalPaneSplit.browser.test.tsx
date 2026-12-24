// Split and New terminal in a terminal pane's own toolbar, on the real stage, pane and terminal view (demo host, Chromium):
// every shell the host runs is one the person can see. The toolbar once put its splits in a right-panel tab that did not
// exist, so five clicks left five shells running in no view.
import { useState } from "react";
import { page } from "vitest/browser";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { useRightPanelStore } from "../rightPanelStore";
import { installTerminalHost } from "../state/terminal";
import { useThreadMux } from "../threads/thread-mode/useThreadMux.tsx";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { terminalRuntimeOf } from "./muxSeam.tsx";
import { spacesStore } from "./spacesStore.ts";

const THREAD = "t-copy";
const OTHER = "t-auth";
const FOLDER = "/work/copy";
let cleanup = () => {};
let fake: FakeHost;

function Screen() {
  const [threadId, select] = useState<string | null>(THREAD);
  const mux = useThreadMux({
    ui: { ...DEFAULT_UI, mode: "threads", threadId }, selectedKey: threadId, writableCwd: FOLDER,
    setUi: (patch) => { if (patch.threadId !== undefined) select(patch.threadId); },
    cardsSettled: false, renderChat: (key) => <div data-chat={key} />,
  });
  return <div style={{ display: "flex", height: 880, width: 1400 }}>{mux.stage(<div data-chat={threadId} />)}</div>;
}

const running = () => fake.terminals.snapshot().filter((terminal) => terminal.live);
const opens = () => fake.received.filter((frame) => frame.type === "terminal_open");
const panes = () => [...document.querySelectorAll<HTMLElement>("section[data-mux-pane-kind=terminal]")].filter((pane) => pane.checkVisibility() && pane.querySelector("canvas") !== null);
/** A button of the pane's own toolbar (several panes share one title, so a name alone would match them all). */
const toolbar = (pane: HTMLElement, label: string) => page.elementLocator(pane.querySelector<HTMLElement>("button[aria-label^=\"" + label + "\"]")!);
const focusedPane = () => document.activeElement?.closest<HTMLElement>("section[data-mux-pane-id]")?.dataset.muxPaneId;

beforeEach(async () => {
  await page.viewport(1440, 900);
  fake = new FakeHost(demoWorld(), { connect: "open" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  await expect.poll(() => client.getSnapshot().connection).toBe("open");
  const uninstall = installTerminalHost(client);
  const first = (await client.terminalOpen({ threadId: THREAD, cwd: FOLDER, cols: 80, rows: 24 })).value!.terminal!;
  spacesStore().drop({
    entity: { kind: "terminal", threadKey: THREAD, terminalId: first.terminalId, machineId: "local", cwd: FOLDER },
    zone: "right", singleEntity: { kind: "chat", threadKey: THREAD }, maxPanes: 6,
  });
  const box = document.createElement("div");
  document.body.append(box);
  const root = createRoot(box);
  cleanup = () => { root.unmount(); uninstall(); client.close(); box.remove(); };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Screen /></HostProvider>);
  await expect.poll(() => panes().length, { timeout: 15_000 }).toBe(1);
});

afterEach(() => {
  cleanup();
  spacesStore().dissolveAll();
  spacesStore().dismissNotice();
  useRightPanelStore.setState({ byThreadKey: {} });
  vi.restoreAllMocks();
});

it("shows every shell that five clicks on Split start, and starts none the stage has no room for", async () => {
  const split = panes()[0]!.querySelector<HTMLElement>("button[aria-label^=\"Split Terminal Horizontally\"]")!;
  for (let click = 0; click < 5; click++) split.click();
  // The stage holds six panes: the chat, the first terminal and four more.
  await expect.poll(() => panes().length).toBe(5);
  expect(running()).toHaveLength(5);
  expect(opens()).toHaveLength(5);
  expect(useRightPanelStore.getState().byThreadKey).toEqual({});
});

it.each([["Horizontally", "horizontal"], ["Vertically", "vertical"]])("Split %s opens beside the pane in its folder with the keyboard focus, and Close ends the shell", async (name, direction) => {
  const source = panes()[0]!.dataset.muxPaneId;
  const first = running()[0]!.terminalId;
  fake.terminals.print(first, "\x1b]7;file://demo/work/copy/packages\x07");
  await expect.poll(() => terminalRuntimeOf(THREAD, first).cwd.liveCwd).toBe("/work/copy/packages");
  await toolbar(panes()[0]!, "Split Terminal " + name).click();
  await expect.poll(() => panes().length).toBe(2);
  const [, opened] = running();
  expect(opened?.cwd).toBe("/work/copy/packages");
  const [left, added] = panes() as [HTMLElement, HTMLElement];
  expect(left.dataset.muxPaneId).toBe(source);
  const split = added.closest<HTMLElement>("[data-mux-split]")!;
  expect(split.dataset.direction).toBe(direction);
  expect(split.contains(left)).toBe(true);
  await expect.poll(focusedPane).toBe(added.dataset.muxPaneId);

  const confirm = vi.spyOn(window, "confirm").mockReturnValue(true);
  await toolbar(added, "Close Terminal").click();
  await expect.poll(() => running().map(({ terminalId }) => terminalId)).not.toContain(opened!.terminalId);
  await expect.poll(() => panes().map((pane) => pane.dataset.muxPaneId)).toEqual([source]);
  expect(running()).toHaveLength(1);
  expect(confirm).toHaveBeenCalledOnce();
});

it("New terminal shows its shell while another chat is the open one", async () => {
  spacesStore().drop({ entity: { kind: "chat", threadKey: OTHER }, zone: "right", maxPanes: 6 });
  await expect.poll(() => document.querySelector("[data-chat=" + OTHER + "]")).not.toBeNull();
  await toolbar(panes()[0]!, "New Terminal").click();
  await expect.poll(() => running().length).toBe(2);
  await expect.poll(() => panes().length).toBe(2);
});

it("New terminal stays a right-panel tab of the open chat", async () => {
  await toolbar(panes()[0]!, "New Terminal").click();
  await expect.poll(() => running().length).toBe(2);
  await expect.poll(() => Object.values(useRightPanelStore.getState().byThreadKey).flatMap((state) => state?.surfaces ?? []))
    .toMatchObject([{ kind: "terminal", activeTerminalId: running()[1]!.terminalId }]);
  expect(panes()).toHaveLength(1);
});
