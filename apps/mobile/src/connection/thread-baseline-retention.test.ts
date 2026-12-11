import { describe, expect, it } from "vite-plus/test";

import {
  parseThreadBaselineIndex,
  serializeThreadBaselineIndex,
  touchThreadBaselineIndex,
} from "./thread-baseline-retention";

describe("thread baseline index", () => {
  it("reads an index written by an older app version and keeps its bot conversations", () => {
    const legacy = JSON.stringify(["env-a:thr-1", "env-a:channel-bot:main", "env-b:thr-2"]);
    const index = parseThreadBaselineIndex(legacy, 100);
    expect(index).toEqual([
      { key: "env-a:thr-1", bytes: 100, bot: false },
      { key: "env-a:channel-bot:main", bytes: 100, bot: true },
      { key: "env-b:thr-2", bytes: 100, bot: false },
    ]);
    const { index: next, evicted } = touchThreadBaselineIndex(
      index,
      { key: "env-b:thr-3", bytes: 100, bot: false },
      { maxOrdinary: 2, maxTotalBytes: 1_000 },
    );
    expect(evicted).toEqual(["env-a:thr-1"]);
    expect(parseThreadBaselineIndex(serializeThreadBaselineIndex(next), 0)).toEqual(next);
  });

  it("makes room with ordinary threads and never drops a pinned bot conversation", () => {
    const { index, evicted } = touchThreadBaselineIndex(
      [
        { key: "e:channel-bot:old", bytes: 400, bot: true },
        { key: "e:thr-1", bytes: 400, bot: false },
        { key: "e:channel-bot:new", bytes: 400, bot: true },
      ],
      { key: "e:channel-member-bot:latest", bytes: 400, bot: true },
      { maxOrdinary: 40, maxTotalBytes: 1_000 },
    );
    // Bots alone are over the budget: every one of them stays, only the ordinary thread goes.
    expect(evicted).toEqual(["e:thr-1"]);
    expect(index.map((entry) => entry.key)).toEqual([
      "e:channel-bot:old",
      "e:channel-bot:new",
      "e:channel-member-bot:latest",
    ]);
  });
});

