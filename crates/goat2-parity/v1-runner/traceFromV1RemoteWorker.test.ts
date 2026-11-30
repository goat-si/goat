import { expect, it } from "vitest";
import { mapLedger } from "./traceFromV1RemoteWorker.ts";

it("marks an unknown ledger event incomplete rather than dropping it silently", () => {
  expect(mapLedger([{ type: "task.created" }, { type: "task.new_event" }], "worker")).toEqual({
    events: [{ kind: "ledger.event", thread: "worker", event: "task.created" }],
    incomplete: "unmapped v1 channel event task.new_event",
  });
});
