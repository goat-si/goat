// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import type { HostClient } from "../../host/client.ts";
import type { Goat2SidebarCard } from "../../sidebar/cardShell.ts";
import { endThreadContextDrag, moveThreadContextDrag, useThreadContextDragGhost } from "../chat/threadContextDrag.ts";
import { useThreadParent } from "../../sidebar/useThreadParent.tsx";

const permitted = vi.hoisted(() => vi.fn(() => true));
vi.mock("../../state/session.ts", () => ({ readEnvironmentScope: permitted }));

it("rechecks the current display edge and access at release without replacing the drag callback", () => {
  const command = vi.fn(async () => ({ ok: true }));
  const client = { command } as unknown as HostClient;
  const root = createRoot(document.createElement("div"));
  const child = { id: "child", launchedBy: { kind: "launch", threadId: "parent" } } as Goat2SidebarCard;
  let drag!: ReturnType<typeof useThreadParent>["drag"];
  function Harness({ card }: { card: Goat2SidebarCard }) {
    drag = useThreadParent(client, {}, new Map([[card.id, card]]), null, vi.fn()).drag;
    return null;
  }
  const render = (card: Goat2SidebarCard) => act(() => root.render(<Harness card={card} />));
  try {
    render(child);
    const sensor = drag;
    expect(sensor("child", null, false)).toBe(true);
    permitted.mockReturnValue(false);
    expect(sensor("child", null, true)).toBe(false);
    permitted.mockReturnValue(true);
    for (const change of [{ archivedAt: "then" }, { organizedParentThreadId: null }, { parent: { threadId: "owner" } }]) {
      render({ ...child, ...change } as Goat2SidebarCard);
      expect(drag).toBe(sensor);
      expect(sensor("child", null, true)).toBe(false);
    }
    expect(command).not.toHaveBeenCalled();
    render(child);
    expect(sensor("child", null, true)).toBe(true);
    expect(command).toHaveBeenCalledExactlyOnceWith({ type: "set_thread_parent", threadId: "child", parentThreadId: null });
  } finally {
    act(() => root.unmount());
  }
});

it("keeps Mux hit testing at the pointer when the label sits beside the list", () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  function Probe() {
    const point = useThreadContextDragGhost();
    return point ? [point.x, point.y, point.labelX].join(",") : null;
  }
  const previous = Object.getOwnPropertyDescriptor(document, "elementFromPoint");
  Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => null });
  try {
    act(() => root.render(<Probe />));
    act(() => moveThreadContextDrag({ x: 95, y: 80 }, { title: "Child", count: 1, action: "top", labelX: 280 }));
    expect(host.textContent).toBe("95,80,280");
  } finally {
    act(() => root.unmount());
    endThreadContextDrag();
    if (previous) Object.defineProperty(document, "elementFromPoint", previous);
    else Reflect.deleteProperty(document, "elementFromPoint");
  }
});
