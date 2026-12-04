import { EnvironmentId, MessageId, RunId, ThreadId } from "@goat/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { describe, expect, it } from "vite-plus/test";

import { resumeHeldQueue, resumeThread } from "./resume-thread";

const runId = RunId.make("run-limited");
const failure = AsyncResult.failure(Cause.fail(new Error("not connected")));

function setup(options: { readonly startTurnFails?: boolean } = {}) {
  const calls: Array<{ readonly command: string; readonly input: unknown }> = [];
  const record =
    (command: string, fails = false) =>
    async (request: { readonly input: unknown }) => {
      calls.push({ command, input: request.input });
      return fails ? failure : AsyncResult.success(undefined);
    };
  const base = {
    thread: {
      environmentId: EnvironmentId.make("env"),
      id: ThreadId.make("thread"),
      runtimeMode: "full-access",
      interactionMode: "default",
    },
    runtimeMode: "full-access",
    interactionMode: "default",
    modelSelection: null,
    messageId: MessageId.make("message"),
    createdAt: "2026-10-30T00:00:00.000Z",
    setRuntimeMode: record("setRuntimeMode"),
    setInteractionMode: record("setInteractionMode"),
    startTurn: record("startTurn", options.startTurnFails),
    resumeQueue: record("resumeQueue"),
  } as const;
  return { calls, base };
}

describe("resumeThread", () => {
  it("resumes a host Plan thread without applying a stale Default draft", async () => {
    const { calls, base } = setup();
    await resumeHeldQueue({ ...base, thread: { ...base.thread, interactionMode: "plan" }, draft: { interactionMode: "default" }, provider: { showInteractionModeToggle: true } });
    expect(calls.map((call) => call.command)).toEqual(["resumeQueue"]);
  });
  it("continues a host Plan run in Plan despite a stale Default selection", async () => {
    const { calls, base } = setup();
    await resumeThread({ ...base, thread: { ...base.thread, interactionMode: "plan" }, interactionMode: "default", resumableRunId: runId, queueHeld: true });
    expect(calls.map((call) => call.command)).toEqual(["startTurn", "resumeQueue"]);
    expect(calls[0]?.input).toMatchObject({ interactionMode: "plan" });
  });
  it("continues the limited run before resuming its held queue", async () => {
    const { calls, base } = setup();
    const result = await resumeThread({ ...base, resumableRunId: runId, queueHeld: true });

    expect(result._tag).toBe("Success");
    expect(calls.map((call) => call.command)).toEqual(["startTurn", "resumeQueue"]);
    expect(calls[0]?.input).toMatchObject({
      manualContinuationOfRunId: runId,
      dispatchMode: "start",
    });
  });

  it("does not resume the queue when the continuation fails", async () => {
    const { calls, base } = setup({ startTurnFails: true });
    const result = await resumeThread({ ...base, resumableRunId: runId, queueHeld: true });

    expect(result).toBe(failure);
    expect(calls.map((call) => call.command)).toEqual(["startTurn"]);
  });

  it("only continues the run when nothing is queued", async () => {
    const { calls, base } = setup();
    await resumeThread({ ...base, resumableRunId: runId, queueHeld: false });

    expect(calls.map((call) => call.command)).toEqual(["startTurn"]);
  });

  it("saves changed runtime mode and continues in the host interaction mode", async () => {
    const { calls, base } = setup();
    await resumeThread({
      ...base,
      runtimeMode: "approval-required",
      interactionMode: "plan",
      resumableRunId: runId,
      queueHeld: false,
    });

    expect(calls.map((call) => call.command)).toEqual([
      "setRuntimeMode",
      "startTurn",
    ]);
    expect(calls[1]?.input).toMatchObject({ interactionMode: "default" });
  });

  it("resumes a held queue directly when no run needs continuing", async () => {
    const { calls, base } = setup();
    await resumeThread({ ...base, resumableRunId: null, queueHeld: true });

    expect(calls.map((call) => call.command)).toEqual(["resumeQueue"]);
  });

  it("regression goat#3656: releases a held queue under the modes the composer shows", async () => {
    const { calls, base } = setup();
    await resumeThread({
      ...base,
      runtimeMode: "approval-required",
      interactionMode: "plan",
      resumableRunId: null,
      queueHeld: true,
    });

    expect(calls.map((call) => call.command)).toEqual([
      "setRuntimeMode",
      "resumeQueue",
    ]);
    expect(calls[0]?.input).toMatchObject({ runtimeMode: "approval-required" });
  });

  it("the queue sheet's Resume applies runtime mode but uses the host interaction mode", async () => {
    const { calls, base } = setup();
    await resumeHeldQueue({
      ...base,
      draft: { runtimeMode: "approval-required", interactionMode: "plan" },
      provider: { showInteractionModeToggle: true },
    });

    expect(calls.map((call) => call.command)).toEqual([
      "setRuntimeMode",
      "resumeQueue",
    ]);
    expect(calls[0]?.input).toMatchObject({ runtimeMode: "approval-required" });
  });

  it("does not change a mirrored Plan thread when the capability is absent", async () => {
    const { calls, base } = setup();
    await resumeHeldQueue({
      ...base,
      thread: { ...base.thread, interactionMode: "plan" },
      draft: { interactionMode: "default" },
      provider: {},
    });
    expect(calls.map((call) => call.command)).toEqual(["resumeQueue"]);
  });

  it("a refused mode change resumes nothing from either Resume", async () => {
    const { calls, base } = setup();
    const refused = async (request: { readonly input: unknown }) => {
      calls.push({ command: "setRuntimeMode", input: request.input });
      return failure;
    };

    const fromComposer = await resumeThread({
      ...base,
      setRuntimeMode: refused,
      runtimeMode: "approval-required",
      resumableRunId: null,
      queueHeld: true,
    });
    const fromSheet = await resumeHeldQueue({
      ...base,
      setRuntimeMode: refused,
      draft: { runtimeMode: "approval-required" },
      provider: undefined,
    });

    expect(fromComposer).toBe(failure);
    expect(fromSheet).toBe(failure);
    expect(calls.map((call) => call.command)).toEqual(["setRuntimeMode", "setRuntimeMode"]);
  });

  it("the queue sheet's Resume before the thread has loaded sends nothing and says why", async () => {
    const { calls, base } = setup();
    const result = await resumeHeldQueue({
      ...base,
      thread: null,
      draft: { runtimeMode: "approval-required" },
      provider: undefined,
    });

    expect(calls).toEqual([]);
    expect(result._tag).toBe("Failure");
    expect(result._tag === "Failure" ? Cause.squash(result.cause) : null).toEqual(
      new Error("This thread is still loading. Try again in a moment."),
    );
  });
});
