import { it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";
import { readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import * as ChannelGateway from "../../../channels/ChannelGateway.ts";
import * as ChannelLedger from "../../../channels/ChannelLedger.ts";
import * as ChannelRuntime from "../../../channels/ChannelRuntime.ts";
import { ChannelRemoteWorkers } from "../../../channels/ChannelRemoteWorkers.ts";
import { commitTransition } from "../../../channels/channelTaskWrites.ts";
import { goatInput, makeHarness, rpcContext, setupBot } from "../../../channels/testkit/ChannelHarness.ts";
import { taskWriteMilestones } from "../../../channels/testkit/channelWriteMilestones.ts";
import { RemoteMachine, correlationOf, remoteScript, until } from "../../../channels/testing/RemoteMachine.ts";
import { mapLedger } from "./traceFromV1RemoteWorker.ts";

// Uses the same channel layers and remote transport as ChannelRemoteWorkers.test.ts. The transport
// stands in for SSH; the channel gateway, dispatcher, observer, ledger and stop logic are v1's.
it.effect("runs the parity remote worker scenario", () => {
  const dir = process.env.GOAT2_PARITY_SCENARIO!;
  const out = process.env.GOAT2_PARITY_OUT!;
  const scenario = JSON.parse(readFileSync(join(dir, "scenario.json"), "utf8"));
  const machine = new RemoteMachine();
  const harness = makeHarness({ sshRemote: machine.layer });
  harness.script.current = remoteScript;
  const events: any[] = [];
  let incomplete: string | undefined;
  const add = (event: any) => events.push({ seq: events.length + 1, ...event });
  const run = Effect.gen(function* () {
    const writes = yield* taskWriteMilestones();
    yield* setupBot;
    const gateway = yield* ChannelGateway.ChannelGateway;
    const runtime = yield* ChannelRuntime.ChannelRuntime;
    const ledger = yield* ChannelLedger.ChannelLedger;
    let running: any;
    for (const step of scenario.steps) {
      if (step.do === "remote_worker_start") {
        machine.loseNextLaunchAnswer = step.lostAnswer;
        yield* gateway.ingest(goatInput("do@mac-studio: keep going", "parity-start"), rpcContext);
        if (!step.lostAnswer) yield* runtime.drain;
        running = yield* until("running", (task) => task.status === "running" && task.worker?.threadId !== undefined);
        yield* Deferred.await(machine.waitIdle);
        for (const _launch of machine.launches) {
          add({ kind: "remote.launched", thread: step.thread, machine: machine.host });
        }
        add({ kind: "remote.binding", thread: step.thread, threads: machine.threads.size,
          matched: running.worker?.threadId === machine.thread(correlationOf(machine)) });
      } else if (step.do === "remote_worker_stop") {
        if (!running) throw new Error("remote_worker_stop requires a running worker");
        yield* commitTransition(ledger, (yield* ledger.getTask(running.taskId))!,
          { type: "task.cancelled", payload: { reason: "Stopped by the person." } },
          { owner: runtime.ownerToken, forward: true });
        const pending = (yield* ledger.listPendingForwards(10)).find((event) => event.event.type === "task.cancelled");
        if (!pending) throw new Error("missing cancellation forward");
        yield* (yield* ChannelRemoteWorkers).stop(pending, runtime.ownerToken);
        yield* writes.waitForForward(pending.sequence);
        for (const interrupt of machine.interrupts) {
          add({ kind: "remote.interrupted", thread: step.thread, cascade: interrupt.stopCascade === true });
        }
      } else throw new Error("remote worker runner: unsupported step " + step.do);
    }
    const sql = yield* SqlClient.SqlClient;
    const rows = yield* sql<{ readonly type: string }>`SELECT type FROM channel_task_events ORDER BY sequence`;
    const ledgerTrace = mapLedger(rows, scenario.steps[0].thread);
    incomplete = ledgerTrace.incomplete;
    for (const event of ledgerTrace.events) add(event);
  }).pipe(Effect.provide(harness.layer));
  return Effect.gen(function* () {
    const exit = yield* Effect.exit(run);
    const failure = exit._tag === "Failure" ? String(exit.cause) : undefined;
    const trace = { v: 1, target: "v1", scenario: scenario.name,
      outcome: failure ? { outcome: "error", reason: failure } : incomplete ? { outcome: "incomplete", reason: incomplete } : { outcome: "ok" },
      events, streams: {}, incomplete: incomplete !== undefined };
    const tmp = out + "." + process.pid + ".tmp";
    writeFileSync(tmp, JSON.stringify(trace, null, 2) + "\n");
    renameSync(tmp, out);
  });
}, 120_000);
