// #5893: the task row menu the shell hands the bot's Tasks list: Open, Archive and Delete, with Archive and Delete held back
// while the task runs, and the pick run on the row's store key.
import { afterEach, describe, expect, it, vi } from "vitest";
import { openTaskRowMenu } from "./useTaskRowMenu.ts";

const menu = vi.hoisted(() => ({ showContextMenuFallback: vi.fn() }));
vi.mock("../contextMenuFallback.ts", () => menu);

afterEach(() => menu.showContextMenuFallback.mockReset());

describe("task row menu (#5893)", () => {
  it("offers Open, Archive and Delete, holds the last two back while the task runs, and runs the pick", async () => {
    const actions = { open: vi.fn(), archive: vi.fn(), remove: vi.fn() };
    menu.showContextMenuFallback.mockResolvedValueOnce("delete").mockResolvedValueOnce("archive").mockResolvedValueOnce(null);
    await openTaskRowMenu("fail-1", false, { x: 1, y: 2 }, actions);
    const [items, position] = menu.showContextMenuFallback.mock.calls[0]!;
    expect(items.map((i: { id: string }) => i.id)).toEqual(["open", "archive", "delete"]);
    expect(items.some((i: { disabled?: boolean }) => i.disabled)).toBe(false);
    expect(items.find((i: { id: string }) => i.id === "delete").destructive).toBe(true);
    expect(position).toEqual({ x: 1, y: 2 });
    expect(actions.remove).toHaveBeenCalledWith("fail-1");
    await openTaskRowMenu("fail-1", false, { x: 1, y: 2 }, actions);
    expect(actions.archive).toHaveBeenCalledWith("fail-1");
    await openTaskRowMenu("run-1", true, { x: 1, y: 2 }, actions);
    const [running] = menu.showContextMenuFallback.mock.calls[2]!;
    expect(running.filter((i: { disabled?: boolean }) => i.disabled).map((i: { id: string }) => i.id)).toEqual(["archive", "delete"]);
    expect(actions.open).not.toHaveBeenCalled();
  });

});
