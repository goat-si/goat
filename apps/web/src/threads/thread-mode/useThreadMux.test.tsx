// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { NewChatOpenTerminal } from "../../mux/NewChatOpenTerminal.tsx";
import { spacesStore } from "../../mux/spacesStore.ts";
import { SIDEBAR_TERMINALS_SPLIT_KEY } from "../../mux/sidebarSplit.ts";
import { DEFAULT_UI } from "../../ui-state/uiState.ts";
import { useThreadMux } from "./useThreadMux.tsx";

const fixture = vi.hoisted(() => {
  const snapshot = { state: { cards: {} }, connection: "open" };
  const client = { getSnapshot: () => snapshot, watchFleet: () => () => {}, projectPages: { partial: false }, lookupProjectCards: vi.fn(async () => true) };
  const runtime = { cwd: { liveCwd: null }, manualTitle: null, status: "running", needsYou: null, everLive: true };
  return {
    threads: vi.fn(), settled: false, client, runtime, drawer: vi.fn(), confirm: vi.fn(), close: vi.fn(), launch: vi.fn(), start: vi.fn(),
    toast: vi.fn(), toggle: (): boolean => false, narrow: false,
  };
});
vi.mock("../../host/HostProvider.tsx", () => ({
  useClient: () => fixture.client,
  useHostSelector: (select: (snapshot: unknown) => unknown) => select(fixture.client.getSnapshot()),
}));
vi.mock("../../mux/useViewport.ts", () => ({ useNarrowViewport: () => fixture.narrow }));
vi.mock("../../surfaces.ts", () => ({
  MUX_THREAD_DROP_EVENT: "goat-thread-context-drop", muxThreadDropTargetProps: () => ({}), useThreadDragPoint: () => null,
  useActiveTerminalThreadIds: () => [], useDrawerTerminalThreadIds: () => [],
  useMuxTerminalRows: (threads: string[]) => ({ listed: new Set(), rows: fixture.threads(threads) ?? [
    { threadId: "a", terminalId: "old", cwd: "/work", live: true, hostTitle: "shell", shell: "zsh", label: "shell" },
  ] }),
  useTerminalRuntimeRevision: () => 0, useTerminalSurfacesVersion: () => 0, terminalSurface: () => null,
  useTerminalRuntime: () => fixture.runtime, terminalRuntimeOf: () => fixture.runtime, terminalLastFocusedAt: () => 0,
  useMuxTerminalFolder: (_key: string, cwd: string | null) => cwd,
  useThreadTerminalDrawer: () => ({ shortcutLabel: "Ctrl+J" }),
  setTerminalToggleOverride: (toggle: () => boolean) => { fixture.toggle = toggle; return () => {}; },
  setAdjacentTerminalResolver: () => () => {}, onTerminalNeedsYou: () => () => {},
  launchMuxTerminal: fixture.launch, launchMuxTerminalDetailed: fixture.launch,
  openTerminalInDrawer: fixture.drawer, closeMuxTerminal: fixture.close, confirmMuxTerminalClose: fixture.confirm, focusMuxTerminal: vi.fn(),
  shortcutActionToast: fixture.toast,
  MuxTerminalPane: ({ terminalId }: { terminalId: string }) => <div data-pty={terminalId} />,
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let host: HTMLDivElement;
let root: Root;
const get = (selector: string) => host.querySelector<HTMLElement>(selector)!;
const click = (selector: string) => act(async () => { get(selector).click(); });
const chord = (code: string, modifiers: KeyboardEventInit = {}) => act(async () => {
  (get("[data-pty]") ?? host).dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, ctrlKey: true, code, ...modifiers }));
});

function Screen({ initial }: { initial: string | null }) {
  const [threadId, select] = useState(initial);
  const mux = useThreadMux({
    ui: { ...DEFAULT_UI, mode: "threads", threadId }, selectedKey: threadId, writableCwd: threadId && "/work",
    setUi: (patch) => { if (patch.threadId !== undefined) select(patch.threadId); },
    cardsSettled: fixture.settled, renderChat: (key) => <div data-chat={key} />,
  });
  return <>
    <button data-thread="" onClick={() => { mux.openThread("a"); select("a"); }} />
    <button data-other="" onClick={() => select("b")} />
    <button data-new="" onClick={() => select(null)} />
    {mux.quickTerminalButton}{mux.terminalsDock}{mux.spacesSection}
    {mux.stage(threadId === null ? <NewChatOpenTerminal onStart={fixture.start} /> : <div data-chat={threadId} />)}
  </>;
}

function render(initial: string | null = "a") {
  act(() => root.render(<Screen initial={initial} />));
}

function standalone(id: string) {
  expect(get("[data-mux-split]")?.dataset.direction).toBeUndefined();
  expect(fixture.drawer).not.toHaveBeenCalled();
  expect(get("[data-chat]")).toBeNull();
  expect(get("[data-pty]")?.dataset.pty).toBe(id);
  expect(get("[data-mux-stage]").dataset.muxPaneKind).toBe("terminal");
}

beforeEach(() => {
  fixture.narrow = false;
  fixture.settled = false;
  fixture.client.projectPages.partial = false;
  fixture.runtime.status = "running";
  fixture.confirm.mockResolvedValue(true);
  fixture.launch.mockResolvedValue({ ok: true, terminalId: "fresh", cwd: "/work" });
  fixture.start.mockResolvedValue("a");
  fixture.close.mockResolvedValue(true);
  localStorage.setItem(SIDEBAR_TERMINALS_SPLIT_KEY, JSON.stringify({ folded: false, openHeight: 200 }));
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 1300, 900));
});
afterEach(() => {
  act(() => root.unmount());
  spacesStore().dissolveAll();
  spacesStore().dismissNotice();
  host.remove();
  vi.restoreAllMocks();
  vi.clearAllMocks();
});

it("opens New terminal in the current thread folder without creating a Space", async () => {
  render();
  await click("[data-sidebar-quick-terminal]");
  expect(fixture.launch).toHaveBeenCalledWith(fixture.client, "a", "/work");
  standalone("fresh");
});

it.each(["[data-sidebar-quick-terminal]", "[data-composer-open-terminal]", "toggle"])("starts a backing thread and shows only its terminal via %s", async (entry) => {
  render(null);
  if (entry === "toggle") await act(async () => { fixture.toggle(); });
  else await click(entry);
  expect(fixture.start).toHaveBeenCalledOnce();
  expect(fixture.launch).toHaveBeenCalledWith(fixture.client, "a", null);
  standalone("fresh");
});

it.each([false, true])("opens an existing terminal row full-stage and returns to its thread, narrow=%s", async (narrow) => {
  fixture.narrow = narrow;
  render("b");
  await click("[data-terminal-row]");
  standalone("old");
  await click("[data-thread]");
  expect(get("[data-chat]")?.dataset.chat).toBe("a");
  expect(get("[data-pty]")).toBeNull();
});

it.each([false, true])("splits only terminals, then restores the focused PTY on dissolve, shift=%s", async (shiftKey) => {
  render();
  await click("[data-terminal-row]");
  await chord("KeyD", { shiftKey });
  expect(get("[data-mux-split]").dataset.direction).toBe(shiftKey ? "vertical" : "horizontal");
  expect(get("[data-chat]")).toBeNull();
  expect(host.querySelectorAll("[data-pty]")).toHaveLength(2);
  await click("[data-terminal-row]");
  expect(get("[data-mux-split]")).toBeTruthy();
  await click("[data-space-dissolve]");
  standalone("old");
});

it("keeps an existing chat's toggle, then quick launch leaves the Space intact", async () => {
  render();
  await act(async () => { expect(fixture.toggle()).toBe(true); });
  expect(get("[data-chat]")?.dataset.chat).toBe("a");
  expect(get("[data-pty]")?.dataset.pty).toBe("old");
  expect(get("[data-mux-split]")?.dataset.direction).toBe("horizontal");
  const before = spacesStore().getSnapshot().spaces.spaces;
  await chord("KeyT", { altKey: true });
  standalone("fresh");
  expect(spacesStore().getSnapshot().spaces.spaces).toEqual(before);
  await click("[data-space-row]");
  expect(get("[data-pty]")?.dataset.pty).toBe("old");
  await chord("KeyW", { altKey: true });
  standalone("old");
});

it("clears terminal selection on navigation, including a trip through New chat", async () => {
  render();
  await click("[data-terminal-row]");
  await click("[data-other]");
  expect(get("[data-chat]").dataset.chat).toBe("b");
  expect(fixture.threads).toHaveBeenLastCalledWith(["a", "b"]);
  await click("[data-terminal-row]");
  await click("[data-new]");
  expect(get("[data-composer-open-terminal]")).toBeTruthy();
  await click("[data-thread]");
  expect(get("[data-chat]").dataset.chat).toBe("a");
});

it("returns to chat on close only when the host confirms it", async () => {
  render();
  await click("[data-terminal-row]");
  fixture.close.mockResolvedValueOnce(false);
  await click("[data-single-close]");
  standalone("old");
  await chord("KeyW");
  expect(fixture.close).toHaveBeenCalledWith(fixture.client, "a", "old");
  expect(get("[data-chat]").dataset.chat).toBe("a");
});

it("does not move back to a terminal whose close finishes after navigation", async () => {
  const pending = Promise.withResolvers<boolean>();
  fixture.close.mockReturnValueOnce(pending.promise);
  render();
  await click("[data-terminal-row]");
  await click("[data-single-close]");
  await click("[data-other]");
  await act(async () => { pending.resolve(true); });
  expect(get("[data-chat]").dataset.chat).toBe("b");
});

it("keeps a pending standalone split out of the next chat", async () => {
  const pending = Promise.withResolvers<{ ok: true; terminalId: string; cwd: string }>();
  fixture.launch.mockReturnValueOnce(pending.promise);
  render();
  await click("[data-terminal-row]");
  await chord("KeyD");
  expect(fixture.launch).toHaveBeenCalledOnce();
  await click("[data-other]");
  await act(async () => { pending.resolve({ ok: true, terminalId: "late", cwd: "/work" }); });
  expect(get("[data-chat]").dataset.chat).toBe("b");
  expect(get("[data-mux-split]")).toBeNull();
  expect(fixture.drawer).not.toHaveBeenCalled();
  expect(fixture.close).toHaveBeenCalledExactlyOnceWith(fixture.client, "a", "late");
});

const splitButton = "section[data-mux-pane-kind=terminal] [data-mux-pane-action=split-right]";

it.each(["its pane is closed", "the Space is left"])("ends only the new shell of a Space split when %s before it starts, and says so", async (gone) => {
  const pending = Promise.withResolvers<{ ok: true; terminalId: string; cwd: string }>();
  render();
  await act(async () => { fixture.toggle(); });
  expect(host.querySelectorAll("section[data-mux-pane-id]")).toHaveLength(2);
  fixture.launch.mockReturnValueOnce(pending.promise);
  await click(splitButton);
  expect(fixture.launch).toHaveBeenCalledOnce();
  await click(gone === "its pane is closed" ? "section[data-mux-pane-kind=terminal] [data-mux-pane-close]" : "[data-other]");
  await act(async () => { pending.resolve({ ok: true, terminalId: "late", cwd: "/work" }); });
  expect(fixture.close).toHaveBeenCalledExactlyOnceWith(fixture.client, "a", "late");
  expect(fixture.toast).toHaveBeenCalledExactlyOnceWith("info", "Could not open a terminal.");
  expect(fixture.drawer).not.toHaveBeenCalled();
});

it("leaves a split shell the host cannot end in its thread's drawer", async () => {
  const pending = Promise.withResolvers<{ ok: true; terminalId: string; cwd: string }>();
  render();
  await act(async () => { fixture.toggle(); });
  fixture.launch.mockReturnValueOnce(pending.promise);
  await click(splitButton);
  await click("[data-other]");
  fixture.close.mockResolvedValueOnce(false);
  await act(async () => { pending.resolve({ ok: true, terminalId: "late", cwd: "/work" }); });
  expect(fixture.drawer).toHaveBeenCalledExactlyOnceWith("a", "late");
});

it("counts splits the host has not answered yet, and starts no shell the stage has no room for", async () => {
  // 700 x 420 holds four panes: the chat, its terminal and two more.
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 700, 420));
  const answers = ["one", "two"].map((terminalId) => ({ terminalId, ...Promise.withResolvers<{ ok: true; terminalId: string; cwd: string }>() }));
  render();
  await act(async () => { fixture.toggle(); });
  for (const { promise } of answers) fixture.launch.mockReturnValueOnce(promise);
  for (let press = 0; press < 3; press++) await chord("KeyD");
  expect(fixture.launch).toHaveBeenCalledTimes(2);
  expect(fixture.toast).toHaveBeenCalledExactlyOnceWith("info", "No room for another pane");
  for (const { terminalId, resolve } of answers) await act(async () => { resolve({ ok: true, terminalId, cwd: "/work" }); });
  expect([...host.querySelectorAll<HTMLElement>("[data-pty]")].map((pty) => pty.dataset.pty).sort()).toEqual(["old", "one", "two"]);
  expect(fixture.close).not.toHaveBeenCalled();
});

it("starts no shell for a standalone split when no further Space fits", async () => {
  const chat = (threadKey: string) => ({ kind: "chat", threadKey }) as const;
  for (let n = 0; n < 8; n++) {
    spacesStore().drop({ entity: chat("x" + n), zone: "right", singleEntity: chat("y" + n), maxPanes: 6 });
    spacesStore().showSingle();
  }
  render();
  await click("[data-terminal-row]");
  await chord("KeyD");
  expect(fixture.launch).not.toHaveBeenCalled();
  expect(fixture.toast).toHaveBeenCalledExactlyOnceWith("info", "8 Spaces is the most GOAT keeps.");
  standalone("old");
});

it.each(["close", "restart", "shortcut"])("requires confirmation before %s while a live PTY reconnects", async (action) => {
  fixture.runtime.status = "starting";
  fixture.confirm.mockResolvedValue(false);
  render();
  await click("[data-terminal-row]");
  if (action === "shortcut") await chord("KeyW");
  else await click(action === "close" ? "[data-single-close]" : "[data-single-restart]");
  expect(fixture.confirm).toHaveBeenCalledOnce();
  expect(fixture.close).not.toHaveBeenCalled();
  expect(fixture.launch).not.toHaveBeenCalled();
  standalone("old");
});

it("releases a replacement PTY if its restart lost the stage while opening", async () => {
  const pending = Promise.withResolvers<{ ok: true; terminalId: string; cwd: string }>();
  fixture.launch.mockReturnValueOnce(pending.promise);
  render();
  await click("[data-terminal-row]");
  await click("[data-single-restart]");
  expect(fixture.launch).toHaveBeenCalledOnce();
  await click("[data-open-chat]");
  await act(async () => { pending.resolve({ ok: true, terminalId: "replacement", cwd: "/work" }); });
  expect(fixture.close).toHaveBeenCalledExactlyOnceWith(fixture.client, "a", "replacement");
  expect(get("[data-chat]").dataset.chat).toBe("a");
});

it.each([[true, 0], [false, 1]])("drops a deleted thread's Space while the host holds other threads back, lookup answered=%s", async (answered, spaces) => {
  fixture.client.projectPages.partial = true;
  fixture.client.lookupProjectCards.mockResolvedValue(answered);
  render();
  await act(async () => { fixture.toggle(); });
  expect(spacesStore().getSnapshot().spaces.spaces).toHaveLength(1);
  // The host has sent every card it sends, and this thread is not one of them: only a lookup can tell why.
  fixture.settled = true;
  await act(async () => { root.render(<Screen initial="a" />); });
  expect(fixture.client.lookupProjectCards).toHaveBeenCalledWith(["a"]);
  expect(spacesStore().getSnapshot().spaces.spaces).toHaveLength(spaces);
});
