import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";

import { OrchestrationV2PendingBackgroundTask, TrimmedNonEmptyString } from "./index.ts";
import { kindUnionWithFallback } from "./orchestrationV2Notification.ts";

const decode = Schema.decodeUnknownSync(OrchestrationV2PendingBackgroundTask);
const encode = Schema.encodeSync(OrchestrationV2PendingBackgroundTask);

describe("a pending background task's nativeItemId", () => {
  it("preserves a native id across versions and rejects blank ids", () => {
    const legacy = { taskId: "b1", kind: "command" };
    const current = { ...legacy, nativeItemId: "toolu_1" };
    const olderReader = Schema.decodeUnknownSync(
      Schema.Struct({ taskId: TrimmedNonEmptyString, kind: Schema.String }),
    );
    expect(decode(legacy)).toEqual(legacy);
    expect(decode(current)).toEqual(current);
    expect(encode(decode(current))).toEqual(current);
    expect(olderReader(current)).toEqual(legacy);
    expect(() => decode({ ...legacy, nativeItemId: " " })).toThrow();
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
