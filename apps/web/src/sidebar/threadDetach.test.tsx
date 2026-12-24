// @vitest-environment jsdom
// #7242: Detach cuts the parent or launcher link. The menu offers it only where there is one on the thread's machine.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
vi.mock("../state/session.ts", () => ({ readEnvironmentScope: () => true }));
import { useThreadParent } from "./useThreadParent.tsx";
import { canDetachThread } from "./threadParent.ts";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const launch = (environmentId: string | null = null) => ({ kind: "launch", threadId: "old", environmentId, via: "thread_launch" });
const card = (over: Partial<Goat2SidebarCard>) => ({ id: "lane", title: "Lane", parent: null, launchedBy: null, ...over }) as Goat2SidebarCard;

it("offers detach for a local parent or launcher only", () => {
  expect(canDetachThread(card({ launchedBy: launch() }))).toBe(true);
  expect(canDetachThread(card({ parent: { threadId: "old" } }))).toBe(true);
  expect(canDetachThread(card({}))).toBe(false);
  expect(canDetachThread(card({ launchedBy: launch("another-machine") }))).toBe(false);
  expect(canDetachThread(card({ launchedBy: launch(), sideChatOf: "main" }))).toBe(false);
});

it("sends the detach to the thread's machine and shows the host's reason when it refuses", async () => {
  const machine = { nodeId: "studio", name: "Studio" };
  const rows = new Map([["lane", card({ launchedBy: launch(), machine })], ["plain", card({ id: "plain" })]]);
  const command = vi.fn(async (): Promise<unknown> => ({ ok: true }));
  const onError = vi.fn();
  let menu!: ReturnType<typeof useThreadParent>["menu"];
  function Harness() { menu = useThreadParent({ command } as unknown as HostClient, {}, rows, null, onError).menu; return null; }
  const root = createRoot(document.createElement("div"));
  act(() => root.render(createElement(Harness)));
  expect(menu("plain", rows.get("plain")!)?.detach).toBeUndefined();
  const detach = menu("lane", rows.get("lane")!)!.detach!;
  await act(async () => { detach(); await Promise.resolve(); });
  expect(command).toHaveBeenCalledExactlyOnceWith({ type: "set_thread_parent", threadId: "lane", parentThreadId: null, detach: true, machine });
  expect(onError).not.toHaveBeenCalled();
  command.mockResolvedValueOnce({ ok: false, error: { message: "This thread stays linked." } });
  await act(async () => { detach(); await Promise.resolve(); await Promise.resolve(); });
  expect(onError).toHaveBeenCalledExactlyOnceWith("This thread stays linked.");
  act(() => root.unmount());
});
