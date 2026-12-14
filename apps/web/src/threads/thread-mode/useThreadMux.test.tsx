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
  const client = { getSnapshot: () => snapshot, watchFleet: () => () => {} };
  const runtime = { cwd: { liveCwd: null }, manualTitle: null, status: "running", needsYou: null, everLive: true };
  return {
    client, runtime, drawer: vi.fn(), close: vi.fn(), launch: vi.fn(), start: vi.fn(),
    toggle: () => false, narrow: false,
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
  useMuxTerminalRows: () => ({ listed: new Set(), rows: [
    { threadId: "a", terminalId: "old", cwd: "/work", live: true, hostTitle: "shell", shell: "zsh", label: "shell" },
  ] }),
  useTerminalRuntimeRevision: () => 0, useTerminalSurfacesVersion: () => 0, terminalSurface: () => null,
  useTerminalRuntime: () => fixture.runtime, terminalRuntimeOf: () => fixture.runtime, terminalLastFocusedAt: () => 0,
  useMuxTerminalFolder: (_key: string, cwd: string | null) => cwd,
  useThreadTerminalDrawer: () => ({ shortcutLabel: "Ctrl+J" }),
  setTerminalToggleOverride: (toggle: () => boolean) => { fixture.toggle = toggle; return () => {}; },
  setAdjacentTerminalResolver: () => () => {}, onTerminalNeedsYou: () => () => {},
  launchMuxTerminal: fixture.launch, launchMuxTerminalDetailed: fixture.launch,
  openTerminalInDrawer: fixture.drawer, closeMuxTerminal: fixture.close, focusMuxTerminal: vi.fn(),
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
    cardsSettled: false, renderChat: (key) => <div data-chat={key} />,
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
