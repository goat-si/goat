// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
const offer = vi.hoisted(() => vi.fn(async () => true));
vi.mock("../board/lazy.ts", () => ({ useBoardCapability: () => true, loadJoinBoardOffer: async () => offer }));
vi.mock("../state/session.ts", () => ({ readEnvironmentScope: () => true }));
vi.mock("./threadParent.ts", () => ({ canNestThread: () => true, isParentRow: () => true }));
import { useThreadParent } from "./useThreadParent.tsx";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
it("offers a board after a move but never joins it automatically", async () => {
  const source = { id: "child", title: "Child" } as Goat2SidebarCard, target = { id: "parent", title: "Parent" } as Goat2SidebarCard;
  const rows = new Map([["child", source], ["parent", target]]); const command = vi.fn(async () => ({ ok: true })); const boardAction = vi.fn(); const client = { command, boardAction } as unknown as HostClient;
  let drag!: (source: string, target: string, drop: boolean) => boolean;
  function Harness() { drag = useThreadParent(client, {}, rows, null, vi.fn()).drag; return null; }
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); act(() => root.render(createElement(Harness)));
  await act(async () => { expect(drag("child", "parent", true)).toBe(true); for (let i = 0; i < 10; i++) await Promise.resolve(); });
  expect(command).toHaveBeenCalledWith({ type: "set_thread_parent", threadId: "child", parentThreadId: "parent" });
  expect(offer).toHaveBeenCalledWith({ source: client, parentThreadId: "parent", parentTitle: "Parent", threadId: "child" }); expect(boardAction).not.toHaveBeenCalled();
  act(() => root.unmount()); host.remove();
});
it("Open board after joining opens the parent thread by its own key, on its Board tab", async () => {
  // The sidebar keys its rows by environment-scoped keys (ThreadSidebarList keyOf), not by thread keys.
  const source = { id: "child", title: "Child" } as Goat2SidebarCard, target = { id: "parent", title: "Parent" } as Goat2SidebarCard;
  const rows = new Map([["goat2-local:child", source], ["goat2-local:parent", target]]); const client = { command: vi.fn(async () => ({ ok: true })), boardAction: vi.fn() } as unknown as HostClient;
  const onOpenThread = vi.fn();
  let drag!: (source: string, target: string, drop: boolean) => boolean;
  function Harness() { drag = useThreadParent(client, {}, rows, null, vi.fn(), onOpenThread).drag; return null; }
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); act(() => root.render(createElement(Harness)));
  await act(async () => { expect(drag("goat2-local:child", "goat2-local:parent", true)).toBe(true); for (let i = 0; i < 10; i++) await Promise.resolve(); });
  const args = (offer.mock.calls.at(-1) as unknown as [{ openBoard?: () => void }])[0];
  expect(onOpenThread).not.toHaveBeenCalled();
  act(() => args.openBoard!());
  expect(onOpenThread).toHaveBeenCalledWith("parent");
  const panel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef("parent"));
  expect(panel.isOpen).toBe(true); expect(panel.activeSurfaceId).toBe("board");
  act(() => root.unmount()); host.remove();
});
