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
