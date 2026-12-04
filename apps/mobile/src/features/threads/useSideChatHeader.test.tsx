import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

const nav = vi.hoisted(() => ({
  routes: [] as Array<{ name: string; params?: Record<string, unknown> }>,
  dispatch: vi.fn(),
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({
    getState: () => ({ index: nav.routes.length - 1, routes: nav.routes }),
    dispatch: nav.dispatch,
    canGoBack: () => nav.routes.length > 1,
    goBack: () => nav.dispatch({ type: "GO_BACK" }),
  }),
  StackActions: {
    pop: () => ({ type: "POP" }),
    replace: (name: string, params: unknown) => ({ type: "REPLACE", name, params }),
  },
}));
const shells = vi.hoisted(() => new Map<string, unknown>());
vi.mock("../../state/entities", () => ({
  useQuietThreadShell: (ref: { threadId: string } | null) =>
    ref === null ? null : (shells.get(ref.threadId) ?? null),
}));
const sideChatCommand = vi.hoisted(() => vi.fn(async () => true));
vi.mock("./useSideChatCommand", () => ({ useSideChatCommand: () => sideChatCommand }));
const executeAction = vi.hoisted(() => vi.fn(async () => true));
vi.mock("../home/useThreadListActions", () => ({
  useThreadActionExecutor: () => executeAction,
}));
import { useSideChatHeader } from "./useSideChatHeader";

const thread = (input: Record<string, unknown>) =>
  ({
    environmentId: "env",
    id: "thread",
    title: "Thread",
    sideChatOf: null,
    lineage: { relationshipToParent: null },
    archivedAt: null,
    deletedAt: null,
    runtime: null,
    latestRun: null,
    hasPendingApprovals: false,
    hasPendingUserInput: false,
    goal: null,
    source: null,
    ...input,
  }) as never;

const parent = thread({
  id: "parent",
  title: "Fix login",
  runtime: { status: "running" },
});
const side = thread({ id: "side", title: "Side chat: Fix login", sideChatOf: "parent" });

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  shells.clear();
  shells.set("parent", parent);
  nav.routes = [];
  nav.dispatch.mockClear();
  sideChatCommand.mockClear();
  executeAction.mockClear();
  executeAction.mockResolvedValue(true);
  container = document.createElement("div");
  root = createRoot(container);
});
afterEach(async () => {
  await act(() => root.unmount());
});

function Probe(props: Parameters<typeof useSideChatHeader>[0]) {
  const header = useSideChatHeader(props);
  return (
    <div>
      {header.title ? <h1>{header.title}</h1> : null}
      {header.subtitle ? <p>{header.subtitle}</p> : null}
      {header.actions.map((action) => (
        <button key={action.id} type="button" onClick={action.onPress}>
          {action.title}
        </button>
      ))}
    </div>
  );
}

async function show(input: { thread: never; canOperateThread?: boolean }) {
  await act(() =>
    root.render(
      <Probe
        thread={input.thread}
        canOperateThread={input.canOperateThread ?? true}
        connected
      />,
    ),
  );
}
const buttons = () => [...container.querySelectorAll("button")].map((button) => button.textContent);
const press = async (label: string) => {
  const button = [...container.querySelectorAll("button")].find(
    (candidate) => candidate.textContent === label,
  );
  if (!button) throw new Error(`Missing ${label}`);
  await act(async () => button.click());
};

it("names a side chat's main thread and what it is doing, with a way back and a way to end it", async () => {
  await show({ thread: side });
  expect(container.querySelector("h1")?.textContent).toBe("Side chat");
  expect(container.querySelector("p")?.textContent).toBe("Fix login · Working");
  expect(buttons()).toEqual(["Back to main thread", "Archive side chat"]);
});

it("goes back to the main thread below it, or swaps to it when it is not below", async () => {
  nav.routes = [
    { name: "Thread", params: { environmentId: "env", threadId: "parent" } },
    { name: "Thread", params: { environmentId: "env", threadId: "side" } },
  ];
  await show({ thread: side });
  await press("Back to main thread");
  expect(nav.dispatch).toHaveBeenLastCalledWith({ type: "POP" });

  nav.routes = [{ name: "Home" }, { name: "Thread", params: { environmentId: "env", threadId: "side" } }];
  await show({ thread: side });
  await press("Back to main thread");
  expect(nav.dispatch).toHaveBeenLastCalledWith({
    type: "REPLACE",
    name: "Thread",
    params: { environmentId: "env", threadId: "parent" },
  });
});

it("archives the side chat and returns to the main thread only when the archive went through", async () => {
  nav.routes = [
    { name: "Thread", params: { environmentId: "env", threadId: "parent" } },
    { name: "Thread", params: { environmentId: "env", threadId: "side" } },
  ];
  executeAction.mockResolvedValueOnce(false);
  await show({ thread: side });
  await press("Archive side chat");
  expect(executeAction).toHaveBeenLastCalledWith("archive", side);
  expect(nav.dispatch).not.toHaveBeenCalled();
  await press("Archive side chat");
  expect(nav.dispatch).toHaveBeenLastCalledWith({ type: "POP" });
});

it("offers the main thread its side chat, which reopens the same one through /side", async () => {
  await show({ thread: parent });
  expect(container.querySelector("h1")).toBeNull();
  expect(container.querySelector("p")).toBeNull();
  expect(buttons()).toEqual(["Open side chat"]);
  await press("Open side chat");
  expect(sideChatCommand).toHaveBeenCalledWith(
    expect.objectContaining({ thread: parent, text: "/side", hasAttachmentsOrContext: false }),
  );
});

it("keeps the side chat label when its main thread is gone and only offers to end it", async () => {
  shells.clear();
  nav.routes = [{ name: "Home" }, { name: "Thread", params: { environmentId: "env", threadId: "side" } }];
  await show({ thread: side });
  expect(container.querySelector("h1")?.textContent).toBe("Side chat");
  expect(container.querySelector("p")).toBeNull();
  expect(buttons()).toEqual(["Archive side chat"]);
  await press("Archive side chat");
  expect(nav.dispatch).toHaveBeenLastCalledWith({ type: "GO_BACK" });
});

it("keeps only the way back without permission and offers nothing on subagents or remote threads", async () => {
  await show({ thread: parent, canOperateThread: false });
  expect(buttons()).toEqual([]);
  await show({ thread: side, canOperateThread: false });
  expect(buttons()).toEqual(["Back to main thread"]);
  expect(container.querySelector("h1")?.textContent).toBe("Side chat");
  await show({
    thread: thread({ id: "worker", lineage: { relationshipToParent: "subagent" } }),
  });
  expect(buttons()).toEqual([]);
  await show({
    thread: thread({ id: "remote", source: { remoteMachine: { name: "Studio", nodeId: "studio" } } }),
  });
  expect(buttons()).toEqual([]);
});
