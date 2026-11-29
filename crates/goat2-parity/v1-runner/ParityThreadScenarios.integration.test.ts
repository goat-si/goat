import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { it } from "@effect/vitest";
import { CommandId, ProjectId, ProviderInstanceId, ThreadId } from "@goat/contracts";
import { checkpointWorkspace } from "@goat/provider-testing/replayWorkspace";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import { readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { CodexOrchestratorReplayHarness } from "../../Adapters/CodexAdapterV2.testkit.ts";
import * as Orchestrator from "../../Orchestrator.ts";
import * as ThreadMessageIntake from "../../ThreadMessageIntake.ts";
import { stampClientCommand } from "../../ThreadPersonIngress.ts";
import * as ProviderReplayHarness from "../ProviderReplayHarness.ts";
import { traceFromV1Threads, v1RefusalCode } from "./traceFromV1Threads.ts";

// Engine-less thread scenarios: start (optionally as a side chat), archive and unarchive, dispatched
// through the inner part of v1's RPC dispatchCommand handler (ws.ts:1689-1716): the command is
// stamped (ThreadPersonIngress.ts stampClientCommand, here with no session) and handed to
// ThreadMessageIntake.dispatchCommand (here with no channel owner), which sends these commands to
// ThreadManagementService.dispatch and on to OrchestratorV2. The driver skips the rest of that
// handler: the RPC schema decode of the command (the driver builds plain command objects), and
// enqueuePublicOrchestrationCommand (ws.ts:453-460: the public memory grant ceiling check and the
// startup command queue). No provider turn runs, so the Codex replay registry gets an empty
// transcript and any engine call fails the run.
//
// A side chat start follows the v1 side chat tab (apps/web/src/components/sideChat/SideChatSurface.tsx:76-114):
// a main thread with a run would be forked (thread.fork sideChat: true), which this driver does not
// do and refuses; a main thread without a run gets thread.create with sideChatOf and the main
// thread's project, model selection, runtime mode, branch and worktree path, interaction mode
// "default" and the title "Side chat: <main title>". The tab never offers a side chat of a side
// chat or of a missing thread (sideChat.logic.ts:45-49); those starts send the same command
// straight to the server, which is the behaviour under test. A missing main thread has no settings
// to copy, so its start copies the scenario's first started thread.
// targets.v1.unsupportedSteps lists steps v1 cannot express; only worker and bot starts may be listed
// (validation enforces it, and this driver fails on any other listed step). Any other step this
// driver does not know fails the run.
const projectId = ProjectId.make("project:parity-threads");
const codexInstanceId = ProviderInstanceId.make("codex");
const threadIdOf = (alias: string) => ThreadId.make("thread:parity:" + alias);

it.live("runs the parity thread scenario", () => Effect.scoped(Effect.gen(function* () {
  const dir = process.env.GOAT2_PARITY_SCENARIO!;
  const out = process.env.GOAT2_PARITY_OUT!;
  const scenario = JSON.parse(readFileSync(join(dir, "scenario.json"), "utf8"));
  if (Object.keys(scenario.streams).length !== 0) throw new Error("thread runner takes scenarios without streams");
  const skipped: Record<string, string> = scenario.targets?.v1?.unsupportedSteps ?? {};
  const cwd = yield* checkpointWorkspace("parity-threads");
  const transcript = yield* CodexOrchestratorReplayHarness.decodeTranscript({
    provider: "codex", protocol: "codex.app-server", version: "unknown", scenario: scenario.name, metadata: {}, entries: [],
  } as any);
  const layer = ProviderReplayHarness.layerProviderReplay(
    { name: scenario.name + "/threads", transcript, commands: [], runtimePolicyOverride: { cwd } } as any,
    CodexOrchestratorReplayHarness as any,
  );

  const aliases = new Map<string, string>(Object.keys(scenario.threads).map((alias) => [threadIdOf(alias) as string, alias]));
  const created = new Set<string>();
  const refusals: Array<{ watermark: number; event: any }> = [];
  const diagnostics: Array<{ step: string; tag: string; message: string }> = [];
  let firstStarted: any;
  let lastArchiveMs = 0;
  let events: any[] = [];

  const run = Effect.gen(function* () {
    const orchestrator = yield* Orchestrator.OrchestratorV2;
    const watermark = Effect.gen(function* () {
      let max = 0;
      for (const alias of Object.keys(scenario.threads)) max = Math.max(max, yield* orchestrator.getThreadEventSequence(threadIdOf(alias)));
      return max;
    });
    const dispatch = (step: any, command: any) => Effect.gen(function* () {
      const exit = yield* Effect.exit(ThreadMessageIntake.dispatchCommand(stampClientCommand(command, undefined as any)));
      if (Exit.isSuccess(exit)) return true;
      const error: any = Option.getOrUndefined(Cause.findErrorOption(exit.cause));
      if (error === undefined) return yield* Effect.failCause(exit.cause);
      const tag = String(error._tag ?? "unknown_error");
      const message = String(error.cause ?? error.message ?? "");
      const code = v1RefusalCode(tag, message);
      diagnostics.push({ step: step.id, tag, message });
      refusals.push({ watermark: yield* watermark, event: { kind: "command.refused", thread: step.thread, command: step.id, code } });
      return false;
    });
    for (const step of scenario.steps) {
      if (skipped[step.id] !== undefined) {
        if (step.do !== "start" || (step.kind !== "worker" && step.kind !== "bot")) {
          throw new Error("thread runner: only a worker or bot start may be unsupported on v1 (step " + step.id + ")");
        }
        continue;
      }
      const threadId = threadIdOf(step.thread);
      if (step.do === "start") {
        if (step.kind !== "user") throw new Error("thread runner: v1 has no " + step.kind + " start (step " + step.id + ")");
        if (step.text !== undefined) throw new Error("thread runner: a start with a first message needs a recording (step " + step.id + ")");
        let command: any;
        if (step.sideChatOf === undefined) {
          if (step.model === undefined) throw new Error("thread runner: start " + step.id + " needs a model");
          command = {
            type: "thread.create", createdBy: "user", creationSource: "web", commandId: CommandId.make("command:parity:" + step.id),
            threadId, projectId, title: "Parity " + step.thread,
            modelSelection: { instanceId: codexInstanceId, model: step.model }, runtimeMode: step.runtimeMode ?? "full-access",
            interactionMode: "default", branch: null, worktreePath: cwd,
          };
        } else {
          if (step.model !== undefined || step.runtimeMode !== undefined) throw new Error("thread runner: a side chat start copies its main thread's settings (step " + step.id + ")");
          const mainId = threadIdOf(step.sideChatOf);
          let parent: any;
          if (scenario.threads[step.sideChatOf]?.absent === true) {
            if (firstStarted === undefined) throw new Error("thread runner: no started thread to copy settings from (step " + step.id + ")");
            parent = { ...firstStarted, id: mainId };
          } else {
            const projection: any = yield* orchestrator.getThreadProjection(mainId);
            if (projection.runs.length > 0) throw new Error("thread runner: the v1 tab forks a main thread with a run; fork is not driven (step " + step.id + ")");
            parent = projection.thread;
          }
          command = {
            type: "thread.create", createdBy: "user", creationSource: "web", commandId: CommandId.make("command:parity:" + step.id),
            threadId, projectId: parent.projectId, title: "Side chat: " + parent.title,
            modelSelection: parent.modelSelection, runtimeMode: parent.runtimeMode, interactionMode: "default",
            branch: parent.branch, worktreePath: parent.worktreePath, sideChatOf: mainId,
          };
        }
        if (yield* dispatch(step, command)) {
          created.add(step.thread);
          if (firstStarted === undefined) firstStarted = (yield* orchestrator.getThreadProjection(threadId)).thread;
        }
      } else if (step.do === "archive") {
        // Separate archives must not share a millisecond stamp: v1 stamps archivedAt with the
        // dispatch time, and a person never archives two threads within one millisecond.
        while (Date.now() <= lastArchiveMs + 1) yield* Effect.sleep("1 millis");
        lastArchiveMs = Date.now();
        yield* dispatch(step, { type: step.archived ? "thread.archive" : "thread.unarchive", commandId: CommandId.make("command:parity:" + step.id), threadId });
      } else throw new Error("thread runner: unsupported step " + JSON.stringify(step));
    }
    const all = new Map<number, any>();
    // Every declared thread is read, the ones declared absent included, so a v1 that creates a thread the
    // scenario says never exists shows up (final review b833fed).
    for (const alias of Object.keys(scenario.threads)) {
      const id = threadIdOf(alias);
      const last = yield* orchestrator.getThreadEventSequence(id);
      if (last <= 0) continue;
      const collected = yield* orchestrator.streamStoredEventsFrom({ threadId: id, afterSequence: 0 }).pipe(Stream.takeUntil((s: any) => s.sequence >= last), Stream.runCollect);
      for (const s of collected) all.set(s.sequence, s);
    }
    // v1 numbers stored events in one sequence across threads: a gap is an event on a thread the scenario
    // does not declare. (A thread created after the last declared event is not seen.)
    const sequences = [...all.keys()].sort((a, b) => a - b);
    sequences.forEach((sequence, index) => {
      if (sequence !== index + 1) throw new Error("v1 stored event " + (index + 1) + " on a thread the scenario does not declare");
    });
    events = [...all.values()];
    // Diagnostic: GOAT2_PARITY_DUMP_EVENTS=<file> writes the stored v1 events and the refusal messages.
    if (process.env.GOAT2_PARITY_DUMP_EVENTS) writeFileSync(process.env.GOAT2_PARITY_DUMP_EVENTS, [...events, { refusals: diagnostics }].map((e) => JSON.stringify(e) + "\n").join(""));
  }).pipe(Effect.provide(layer as any));

  const exit = yield* Effect.exit(run);
  const trace = traceFromV1Threads({ scenario, stored: events, threadAliases: aliases, workspace: cwd, refusals, failure: Exit.isFailure(exit) ? Cause.pretty(exit.cause) : undefined });
  const tmp = out + "." + process.pid + ".tmp";
  writeFileSync(tmp, JSON.stringify(trace, null, 2) + "\n");
  renameSync(tmp, out);
}).pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)))), 120_000);
