import { expect, it, vi } from "vite-plus/test";

const calls = vi.hoisted(() => ({ list: vi.fn(), details: vi.fn() }));
vi.mock("./mobileBotHomeItems", () => ({ message: (key: string, element: unknown) => ({ key, render: () => element }) }));
vi.mock("./MobileBotTaskList", () => ({ mobileBotTaskListItems: calls.list }));
vi.mock("./mobileBotWorkDetails", () => ({ mobileBotWorkDetails: calls.details }));
vi.mock("../../components/motion/PerceivedLatencySkeleton", () => ({ PerceivedLatencySkeleton: () => null }));
import { mobileBotTaskSectionItems } from "./mobileBotTaskSection";

it("keeps loading, task and expanded detail keys in order", () => {
  const entry = { row: { task: { taskId: "one" } } };
  calls.details.mockReturnValue([{ key: "detail", render: () => null }]);
  calls.list.mockImplementation((props) => [
    { key: "task", render: () => null }, ...props.details("one"), { key: "tail", render: () => null },
  ]);
  const base = {
    detailWork: { inProgress: [entry], done: [] }, detailRows: [], detailOpenable: true,
    detailSupported: true, detailError: null, detailPending: false, detailGroups: [],
    detailLinks: () => null, detailOpenThread: () => {},
  } as unknown as Parameters<typeof mobileBotTaskSectionItems>[0];
  expect(mobileBotTaskSectionItems({ ...base, loading: true, showList: false }).map((i) => i.key)).toEqual(["tasks-loading"]);
  expect(mobileBotTaskSectionItems({ ...base, loading: false, showList: true }).map((i) => i.key)).toEqual(["task", "detail", "tail"]);
  expect(mobileBotTaskSectionItems({ ...base, loading: true, showList: true }).map((i) => i.key)).toEqual(["tasks-loading", "task", "detail", "tail"]);
  expect(calls.details).toHaveBeenCalledWith(expect.objectContaining({ entry, groupChildren: null }));
});
