import { afterEach, describe, expect, it } from "vite-plus/test";

import type { ThreadListV2ListItem } from "../threads/threadListV2ListItems";
import { filterPriorityListItems, resetThreadsTabFilterForTests, setThreadsTabFilter } from "./threadsTabFilter";

const item = (type: string, key: string) => ({ type, key }) as unknown as ThreadListV2ListItem;

afterEach(() => resetThreadsTabFilterForTests());

describe("Threads tab Priority chip", () => {
  it("keeps the Priority header and its rows, up to the next header", () => {
    const items = [
      item("v2-working-shelf", "w"),
      item("v2-priority-header", "p"),
      item("v2-thread", "a"),
      item("v2-pending", "b"),
      item("v2-threads-header", "t"),
      item("v2-thread", "c"),
    ];
    expect(filterPriorityListItems(items).map((entry) => entry.key)).toEqual(["p", "a", "b"]);
  });

  it("is empty when there is no Priority section", () => {
    expect(filterPriorityListItems([item("v2-threads-header", "t"), item("v2-thread", "c")])).toEqual([]);
    setThreadsTabFilter("priority");
  });
});
