import { describe, expect, it } from "vite-plus/test";
import * as Schema from "effect/Schema";
import {
  ChannelWorkerObservation,
  ChannelWorkerResult,
  channelWorkerObservationEquals,
} from "./channelWorkerObservation.ts";
import { ThreadResultReport } from "./threadResult.ts";

const decodeReport = Schema.decodeUnknownSync(ThreadResultReport);

describe("channel run evidence contract", () => {
  const decode = Schema.decodeUnknownSync(ChannelWorkerObservation);
  const base = {
    pullRequests: [],
    needsYou: [],
    result: { runId: "run-1", tests: { ok: true }, observedCheckPending: true },
  };
  const check = {
    status: "completed",
    command: "vp test run",
    exitCode: 1,
    durationMs: 1250,
    at: "2026-10-12T00:00:00.000Z",
    outputTail: "failed",
  };

  it("decodes old observations, lets older readers ignore new evidence, and strips observedCheck from agent reports", () => {
    const {
      reportedOutcome: _outcome,
      observedCheck: _check,
      observedCheckPending: _pending,
      ...oldResultFields
    } = ChannelWorkerResult.fields;
    const old = Schema.decodeUnknownSync(
      Schema.Struct({
        ...ChannelWorkerObservation.fields,
        result: Schema.optional(Schema.Struct(oldResultFields)),
      }),
    );
    const legacy = {
      pullRequests: [],
      needsYou: [],
      result: { runId: "run-1", tests: { ok: true } },
    };
    const newer = {
      ...legacy,
      result: {
        ...legacy.result,
        reportedOutcome: "succeeded",
        observedCheck: check,
        observedCheckPending: false,
      },
    };
    expect(decode(legacy)).toEqual(legacy);
    expect(old(newer)).toEqual(legacy);

    const reported = decodeReport({
      outcome: "succeeded",
      tests: { ok: true },
      observedCheck: check,
      observedCheckPending: false,
    });
    expect(reported).toEqual({ outcome: "succeeded", tests: { ok: true } });

    const approval = { requestId: "request-1", threadId: "thread-1", host: "studio" };
    const obs = (ref: typeof approval & { environmentId?: string }) =>
      decode({ ...base, needsYou: [{ kind: "approval", since: check.at, approval: ref }] });
    expect(channelWorkerObservationEquals(obs(approval), obs({ ...approval, environmentId: "studio-old" }))).toBe(false);
    expect(
      channelWorkerObservationEquals(
        obs({ ...approval, environmentId: "studio-old" }),
        obs({ ...approval, environmentId: "studio-new" }),
      ),
    ).toBe(false);
  });
});
