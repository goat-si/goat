import { beforeEach, describe, expect, it, vi } from "vitest";
import type { BoardSource } from "../features/board/boardSource.ts";
const add = vi.hoisted(() => vi.fn());
vi.mock("../components/ui/toast.tsx", () => ({ toastManager: { add } }));
import { offerJoinBoard } from "./JoinBoardToast.tsx";
const summary = { boardId: "brd_parent", ownerThreadId: "parent", epoch: "e", highWater: 0, retainedFromSeq: 1, activeMemberCount: 1, planRevision: 0, tombstoned: false, readOnly: false };
function source(hasBoard: boolean, boardWs = true) {
  const boardAction = vi.fn(async (action: { action: string }) => ({ reqId: "r", ok: true, value: { boardAction: action.action === "summary" ? { action: "summary", boardId: "brd_parent", ...(hasBoard ? { summary } : {}) } : { action: "join_thread", result: {} } } }));
  return { boardAction, client: { boardAction, subscribeBoard: vi.fn(), watchHostStatus: (cb: (status: { boardWs?: boolean }) => void) => { cb({ boardWs }); return () => {}; } } as unknown as BoardSource };
}
describe("offerJoinBoard", () => {
  beforeEach(() => add.mockReset());
  it("checks the remote capability before offering a join and sends both actions to the parent machine", async () => {
    const f = source(true);
    const machine = { nodeId: "peer", name: "Studio" };
    const offer = { parentThreadId: "parent", parentTitle: "Parent", threadId: "child", machine };
    expect(await offerJoinBoard({ ...offer, source: f.client })).toBe(false);
    expect(f.boardAction).not.toHaveBeenCalled();
    expect(await offerJoinBoard({ ...offer, source: { ...f.client, watchHostStatus: cb => {
      cb({ boardWs: true, remoteBoard: true });
      return () => {};
    } } })).toBe(true);
    expect(f.boardAction).toHaveBeenCalledWith({ action: "summary", boardId: "brd_parent" }, machine);
    add.mock.calls[0]![0].actionProps.onClick();
    expect(f.boardAction).toHaveBeenLastCalledWith({ action: "join_thread", boardId: "brd_parent", threadId: "child" }, machine);
  });
  it("asks nothing when the host does not serve boards", async () => {
    const f = source(true, false);
    expect(await offerJoinBoard({ source: f.client, parentThreadId: "parent", parentTitle: "Parent", threadId: "child" })).toBe(false);
    expect(add).not.toHaveBeenCalled();
    expect(f.boardAction).not.toHaveBeenCalled();
  });
  it("does not offer or join when no board exists", async () => {
    const f = source(false); expect(await offerJoinBoard({ source: f.client, parentThreadId: "parent", parentTitle: "Parent", threadId: "child" })).toBe(false);
    expect(add).not.toHaveBeenCalled(); expect(f.boardAction.mock.calls.map(c => c[0].action)).toEqual(["summary"]);
  });
  it("joins only after the person clicks the toast action", async () => {
    const f = source(true); expect(await offerJoinBoard({ source: f.client, parentThreadId: "parent", parentTitle: "Parent", threadId: "child" })).toBe(true);
    expect(f.boardAction).toHaveBeenCalledTimes(1); add.mock.calls[0]![0].actionProps.onClick(); await Promise.resolve(); await Promise.resolve();
    expect(f.boardAction).toHaveBeenCalledTimes(2); expect(f.boardAction).toHaveBeenLastCalledWith({ action: "join_thread", boardId: "brd_parent", threadId: "child" });
  });
  it("offers Open board once joined, which shows the parent's board", async () => {
    const f = source(true); const openBoard = vi.fn();
    expect(await offerJoinBoard({ source: f.client, parentThreadId: "parent", parentTitle: "Parent", threadId: "child", openBoard })).toBe(true);
    add.mock.calls[0]![0].actionProps.onClick(); await Promise.resolve(); await Promise.resolve();
    const joined = add.mock.calls[1]![0];
    expect(joined.type).toBe("success"); expect(joined.actionProps.children).toBe("Open board"); expect(openBoard).not.toHaveBeenCalled();
    joined.actionProps.onClick(); expect(openBoard).toHaveBeenCalledTimes(1);
  });
});
