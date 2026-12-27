import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";

import { OrchestrationV2PendingBackgroundTask, TrimmedNonEmptyString } from "./index.ts";
import { kindUnionWithFallback } from "./orchestrationV2Notification.ts";

const decode = Schema.decodeUnknownSync(OrchestrationV2PendingBackgroundTask);
const encode = Schema.encodeSync(OrchestrationV2PendingBackgroundTask);

describe("a pending background task's nativeItemId", () => {
  it("decodes and encodes the turn item that started the work", () => {
    const task = decode({ taskId: "b1", kind: "command", nativeItemId: "toolu_1" });
    expect(task).toEqual({ taskId: "b1", kind: "command", nativeItemId: "toolu_1" });
    expect(encode(task)).toEqual({ taskId: "b1", kind: "command", nativeItemId: "toolu_1" });
  });

  it("decodes a task from before the field without one", () => {
    expect(decode({ taskId: "b1", kind: "command" })).toEqual({ taskId: "b1", kind: "command" });
  });

  it("refuses a blank id", () => {
    expect(() => decode({ taskId: "b1", kind: "command", nativeItemId: " " })).toThrow();
  });

  it("is dropped by a reader that predates it", () => {
    const olderReader = Schema.decodeUnknownSync(
      Schema.Struct({ taskId: TrimmedNonEmptyString, kind: Schema.String }),
    );
    expect(olderReader({ taskId: "b1", kind: "command", nativeItemId: "toolu_1" })).toEqual({
      taskId: "b1",
      kind: "command",
    });
  });
});

describe("a pending workflow", () => {
  const workflow = {
    taskId: "wf-1",
    description: "Review",
    kind: "workflow",
    progress: {
      name: "review",
      phase: { position: 2, count: 3, title: "Verify" },
      done: 4,
      failed: 1,
      total: 9,
    },
  };

  it("keeps its kind and progress both ways", () => {
    const task = decode(workflow);
    expect(task).toEqual(workflow);
    expect(encode(task)).toEqual(workflow);
  });

  it("needs no progress", () => {
    expect(decode({ taskId: "wf-1", kind: "workflow" })).toEqual({ taskId: "wf-1", kind: "workflow" });
  });

  it("refuses a phase before the first", () => {
    const phase = { position: 0, count: 3, title: "Verify" };
    expect(() =>
      decode({ ...workflow, progress: { ...workflow.progress, phase } }),
    ).toThrow();
  });

  it("is a background task to a reader from before the kind", () => {
    const fields = { taskId: TrimmedNonEmptyString };
    const olderReader = Schema.decodeUnknownSync(
      kindUnionWithFallback(
        [
          Schema.Struct({ ...fields, kind: Schema.Literal("command") }),
          Schema.Struct({ ...fields, kind: Schema.Literal("background_task") }),
        ],
        (kind) => Schema.Struct({ ...fields, kind }),
        ({ taskId }) => ({ taskId, kind: "background_task" }),
      ),
    );
    expect(olderReader(workflow)).toEqual({ taskId: "wf-1", kind: "background_task" });
  });
});
