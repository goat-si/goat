// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { BoardHostClient } from "../features/board/boardClient.ts";
const confirm = vi.hoisted(() => vi.fn());
vi.mock("../confirmDialog.ts", () => ({ confirmWithDialogFallback: confirm }));
import { LiveRescueMenu } from "./LiveRescueMenu.tsx";
import "../i18n/groups/board.ts";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let dispose: (() => void) | undefined;
afterEach(() => { dispose?.(); dispose = undefined; confirm.mockReset(); document.body.innerHTML = ""; });
function setup() {
  let card = { activeRunId: "run-1" }; const command = vi.fn(async () => ({ ok: true })); const changeOrchestration = vi.fn(async () => ({ ok: true }));
  const client = { subscribe: () => () => {}, getSnapshot: () => ({ state: { cards: { child: card } } }), command, changeOrchestration } as unknown as BoardHostClient;
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  act(() => root.render(createElement(LiveRescueMenu, { client, threadKey: "child", title: "Child", onOpenThread: vi.fn() })));
  dispose = () => act(() => root.unmount());
  return { host, command, changeOrchestration, setRun: (id: string) => { card = { activeRunId: id }; } };
}
it("confirms before stopping the thread", async () => {
  confirm.mockResolvedValue(true); const f = setup(); act(() => f.host.querySelector<HTMLButtonElement>("[data-board-rescue]")!.click());
  await act(async () => { f.host.querySelector<HTMLButtonElement>("[data-board-stop]")!.click(); await Promise.resolve(); });
  expect(confirm).toHaveBeenCalledTimes(1); expect(f.command).toHaveBeenCalledWith({ type: "stop_thread", threadId: "child" });
});
it("force stops the run captured when the menu opened", async () => {
  confirm.mockResolvedValue(true); const f = setup(); act(() => f.host.querySelector<HTMLButtonElement>("[data-board-rescue]")!.click());
  await act(async () => { f.host.querySelector<HTMLButtonElement>("[data-board-force-stop]")!.click(); await Promise.resolve(); });
  expect(f.changeOrchestration).toHaveBeenCalledWith(expect.objectContaining({ op: "force_stop", input: expect.objectContaining({ threadId: "child", runId: "run-1" }) }));
});
it("does not stop a run that changed during confirmation", async () => {
  let resolve!: (value: boolean) => void; confirm.mockReturnValue(new Promise<boolean>(r => { resolve = r; })); const f = setup(); act(() => f.host.querySelector<HTMLButtonElement>("[data-board-rescue]")!.click());
  act(() => f.host.querySelector<HTMLButtonElement>("[data-board-force-stop]")!.click()); f.setRun("run-2"); await act(async () => { resolve(true); await Promise.resolve(); });
  expect(f.command).not.toHaveBeenCalled(); expect(f.changeOrchestration).not.toHaveBeenCalled(); expect(f.host.querySelector("[data-board-rescue-error]")).not.toBeNull();
});
