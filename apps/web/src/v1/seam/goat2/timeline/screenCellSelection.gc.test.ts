import { expect, it } from "vitest";
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";
import type { LogLine } from "../../../../host/wire.ts";
import { line, item } from "../../../../host/fakeHost.ts";
import { screenCellImagesByToolItem } from "./screenCellThumbnails.tsx";

it("does not retain superseded histories or their completed items", async () => {
  setFlagsFromString("--expose_gc");
  const collect = runInNewContext("gc") as () => void;
  function setup() {
    const refs: Array<[WeakRef<object>, WeakRef<object>]> = [];
    for (let i = 0; i < 30; i++) {
      const body = item("t", "r", `id${i}`, "2026-01-01T00:00:00Z", {
        type: "screen_cell", cellStatus: "completed", action: "observe", durationMs: 1, images: [],
      } as never);
      const lines: LogLine[] = [line(i, "2026-01-01T00:00:00Z", { type: "item.completed", runId: "r", engineLocator: null, item: body })];
      screenCellImagesByToolItem(lines);
      refs.push([new WeakRef(lines), new WeakRef(body)]);
    }
    return refs;
  }
  const refs = setup();
  for (let i = 0; i < 4; i++) {
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
    collect();
  }
  expect(refs.filter(([history, entry]) => history.deref() || entry.deref())).toHaveLength(0);
});
