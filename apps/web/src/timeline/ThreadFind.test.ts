import { describe, expect, it } from "vitest";
import { item, line } from "../host/fakeHost.ts";
import { projectGoat2Thread } from "./testing/projectGoat2Thread.ts";
import { findProjectedMatches } from "./ThreadFind.tsx";

const time = "2026-11-28T01:00:00.000Z";
describe("thread find projection", () => {
  it("counts displayed markdown text in message order and ignores tool output", () => {
    const lines = [
      line(1, time, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      line(2, time, { type: "item.completed", runId: "r", engineLocator: null, item: item("t", "r", "a", time, { type: "assistant_message", messageId: "m", text: "Needle **needle**", streaming: false }) }),
      line(3, time, { type: "item.completed", runId: "r", engineLocator: null, item: item("t", "r", "c", time, { type: "command_execution", input: "needle", exitCode: 0, output: "needle" }) }),
    ];
    const projection = projectGoat2Thread({ threadId: "t", lines, streaming: {} });
    expect(findProjectedMatches(projection.visibleTurnItems, "needle")).toEqual([
      { entryId: "m", runId: "r", occurrence: 0 }, { entryId: "m", runId: "r", occurrence: 1 },
    ]);
    expect(findProjectedMatches(projection.visibleTurnItems, "")).toEqual([]);
  });

  it("matches inline skill display names when skills are provided", () => {
    const lines = [
      line(1, time, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      line(2, time, {
        type: "item.completed",
        runId: "r",
        engineLocator: null,
        item: item("t", "r", "u", time, {
          type: "user_message",
          createdBy: "user",
          creationSource: "web",
          messageId: "m-skill",
          inputIntent: "steer",
          text: "Please run $code-review on this PR",
          attachments: [],
        }),
      }),
    ];
    const projection = projectGoat2Thread({ threadId: "t", lines, streaming: {} });
    expect(findProjectedMatches(projection.visibleTurnItems, "Code Review")).toEqual([]);
    expect(
      findProjectedMatches(projection.visibleTurnItems, "Code Review", undefined, [
        { name: "code-review", displayName: "Code Review" },
      ]),
    ).toEqual([{ entryId: "m-skill", runId: "r", occurrence: 0 }]);
  });
});
