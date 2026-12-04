import {
  CommandId,
  MessageId,
  ModelSelection,
  ProjectId,
  RunId,
  SuperRoomError,
  ThreadId,
  type SuperRoomChange,
  type SuperRoomView,
} from "@goat/contracts";
import * as Cause from "effect/Cause";
import * as Exit from "effect/Exit";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { AutomationHold } from "../automationHold.ts";
import { forkParked } from "../serverActivation.ts";
import { ProjectService } from "../project/ProjectService.ts";
import { ThreadLaunchService } from "../orchestration-v2/ThreadLaunchService.ts";
import {
  isTerminalRunStatus,
  ThreadManagementService,
} from "../orchestration-v2/ThreadManagementService.ts";
import { makeRoomStore, type RoomWork } from "./RoomStore.ts";
import { ProviderRegistry } from "../provider/ProviderRegistryService.ts";
import { ServerSettingsService } from "../serverSettings.ts";
import { roomProviders } from "./roomProviders.ts";
import { publicRoomPreview, publicRoomReply } from "./roomProtocol.ts";

export class SuperRoomService extends Context.Service<
  SuperRoomService,
  {
    read: (
      p: ProjectId,
      before?: number,
      roomId?: string,
    ) => Effect.Effect<SuperRoomView, SuperRoomError>;
    directory: Stream.Stream<
      readonly { projectId: ProjectId; memberThreadIds: readonly ThreadId[] }[],
      SuperRoomError
    >;
    change: (
      p: ProjectId,
      c: SuperRoomChange,
      roomId?: string,
    ) => Effect.Effect<void, SuperRoomError>;
  }
>()("goat/superRoom/SuperRoomService") {}
const decodeModel = Schema.decodeEffect(Schema.fromJsonString(ModelSelection));
const deliveryId = (j: RoomWork) => "super:" + j.seq + ":" + j.handle + ":" + j.attempt;
const stopCommandId = (run: string) => CommandId.make("super:interrupt:" + run);
const isRoomError = Schema.is(SuperRoomError);
const describe = (error: unknown) => (error instanceof Error ? error.message : String(error));
const storageError = (e: unknown) =>
  isRoomError(e) ? e : new SuperRoomError({ message: "Could not access the project room." });

export const layer = Layer.effect(
  SuperRoomService,
  Effect.gen(function* () {
    const store = yield* makeRoomStore;
    const roomChanges = yield* SubscriptionRef.make(0);
    const projects = yield* ProjectService;
    const launches = yield* ThreadLaunchService;
    const threads = yield* ThreadManagementService;
    const automation = yield* AutomationHold;
    const wake = yield* Queue.sliding<void>(1);
    const registry = yield* ProviderRegistry;
    const settings = yield* ServerSettingsService;
    const getProject = (p: ProjectId) =>
      projects
        .getById(p)
        .pipe(
          Effect.flatMap((result) =>
            Effect.fromOption(result).pipe(
              Effect.mapError(() => new SuperRoomError({ message: "Project no longer exists." })),
            ),
          ),
        );
    const directory = Effect.fn("SuperRoom.directory")(function* (p: ProjectId) {
      const project = yield* getProject(p);
      return roomProviders(p, project, yield* settings.getSettings, yield* registry.getProviders);
    });
    const start = Effect.fn("SuperRoom.startDelivery")(function* (j: RoomWork) {
      const confirm = store.allowed(j).pipe(Effect.orElseSucceed(() => false));
      if (!(yield* confirm)) return;
      const providers = yield* directory(j.project);
      const model = yield* decodeModel(j.model);
      const provider = providers.find((entry) => entry.handle === model.instanceId);
      if (!provider)
        return yield* new SuperRoomError({
          message: "This provider is no longer available in the project.",
        });
      const createId = CommandId.make("super:create:" + j.thread);
      if (!(yield* threads.hasReceipt(createId))) {
        yield* launches.launch({
          projectId: j.project,
          threadId: j.thread,
          commandId: createId,
          title: "Super · " + provider.label,
          modelSelection: model,
          runtimeMode: "approval-required",
          interactionMode: "default",
          workspaceStrategy: { type: "root" },
          createdBy: "user",
          creationSource: "web",
          confirm,
        });
      }
      const safeTarget = threads
        .getProjectThreadRecords({ projectId: j.project, threadId: j.thread }, [])
        .pipe(
          Effect.map(
            ({ thread }) =>
              thread.runtimeMode === "approval-required" && thread.archivedAt === null,
          ),
          Effect.orElseSucceed(() => false),
        );
      if (!(yield* safeTarget))
        return yield* new SuperRoomError({
          message: "Open the member thread and restore Supervised mode before retrying.",
        });
      const id = deliveryId(j);
      const prompt = yield* store.prepare(
        j,
        providers.map((p) => p.handle),
      );
      if (prompt === null) return;
      const sent = yield* threads.sendToThread({
        projectId: j.project,
        threadId: j.thread,
        commandId: CommandId.make(id),
        messageId: MessageId.make(id),
        text: prompt,
        attachments: [],
        modelSelection: model,
        mode: "queue",
        createdBy: j.sender ? "agent" : "user",
        ...(j.sender ? { senderThreadId: ThreadId.make(j.sender) } : {}),
        creationSource: "web",
        refuseUnrestorableWorktree: true,
        confirm: Effect.zipWith(confirm, safeTarget, (a, b) => a && b),
      });
      yield* store.sent(j, sent.run.id);
    });
    const observe = Effect.fn("SuperRoom.observeDelivery")(function* (j: RoomWork, runId: RunId) {
      const { runs } = yield* threads.getThreadRecords(j.thread, ["runs"], { runIds: [runId] });
      const run = runs.find((r) => r.id === runId);
      if (run?.status === "failed") {
        const { turnItems } = yield* threads.getThreadRecords(j.thread, ["turnItems"], {
          turnItemRunId: runId,
          turnItemTypes: ["error"],
        });
        const lastError = turnItems.findLast((item) => item.type === "error");
        yield* store.fail(j, lastError?.failure.message || run.status);
        return;
      }
      if (!run || ["cancelled", "interrupted", "rolled_back"].includes(run.status)) {
        if (
          (run?.status === "cancelled" || run?.status === "interrupted") &&
          (yield* threads.hasReceipt(stopCommandId(runId)))
        ) {
          yield* store.recordInterrupted(j);
          return;
        }
        yield* store.fail(j, run?.status ?? "Member run is missing.");
        return;
      }
      if (run.status !== "completed") return;
      const { turnItems } = yield* threads.getThreadRecords(j.thread, ["turnItems"], {
        turnItemRunId: runId,
        turnItemTypes: ["assistant_message", "approval_request"],
      });
      const item = turnItems.findLast(
        (i) =>
          i.type === "assistant_message" &&
          !i.streaming &&
          i.phase !== "commentary" &&
          i.phase !== "partial_answer",
      );
      const providers = yield* directory(j.project);
      const reply =
        item?.type === "assistant_message"
          ? publicRoomReply(
              item.text,
              j.handle,
              providers.map((p) => p.handle),
            )
          : null;
      if (!reply) {
        const ids = turnItems.flatMap((i) => (i.type === "approval_request" ? [i.requestId] : []));
        const requests = ids.length
          ? (yield* threads.getThreadRecords(j.thread, ["runtimeRequests"], {
              runtimeRequestIds: ids,
            })).runtimeRequests
          : [];
        yield* store.fail(
          j,
          requests.some((r) => r.decision === "decline")
            ? "An approval was declined during this run. The member did not publish a reply."
            : "The member finished without publishing a ROOM_REPLY.",
        );
        return;
      }
      let tokens: number | null = null;
      if (run.activeAttemptId) {
        const { providerTurns } = yield* threads.getThreadRecords(j.thread, ["providerTurns"], {
          providerTurnAttemptIds: [run.activeAttemptId],
        });
        if (
          providerTurns.length &&
          providerTurns.every((t) => t.turnTokenUsage?.usageStatus === "complete")
        ) {
          tokens = providerTurns.reduce(
            (n, t) =>
              n + (t.turnTokenUsage?.inputTokens ?? 0) + (t.turnTokenUsage?.outputTokens ?? 0),
            0,
          );
        }
      }
      yield* store.finish(j, reply, tokens, providers);
    });
    // The single room worker revisits stopping deliveries once per tick. Count even
    // acknowledged interrupts: providers may accept a request without terminating.
    const maxStopAttempts = 5;
    const stopAttempts = new Map<string, { interrupting: boolean; attempts: number }>();
    const reconcileStop = Effect.fn("SuperRoom.reconcileStop")(function* (j: RoomWork) {
      const id = deliveryId(j);
      const progress = stopAttempts.get(id) ?? { interrupting: false, attempts: 0 };
      let run = j.run;
      const check = yield* Effect.gen(function* () {
        if (!run) {
          run = yield* store.dispatchedRun(j, id);
          if (!run) return false;
          yield* store.sent(j, run);
        }
        const runId = RunId.make(run);
        const { runs } = yield* threads.getThreadRecords(j.thread, ["runs"], { runIds: [runId] });
        const current = runs.find((entry) => entry.id === runId);
        if (!current) return false;
        if (isTerminalRunStatus(current.status)) return true;
        // A run discovered on the last lookup still gets its own interrupt budget.
        if (!progress.interrupting) {
          progress.interrupting = true;
          progress.attempts = 0;
        }
        if (progress.attempts >= maxStopAttempts) return false;
        const response = yield* threads.interruptThread({
          projectId: j.project,
          threadId: j.thread,
          runId,
          commandId: stopCommandId(run),
          cancelIfQueued: true,
        });
        return response.type === "already_terminal";
      }).pipe(Effect.timeout("30 seconds"), Effect.exit);
      if (Exit.isFailure(check) && Cause.hasInterruptsOnly(check.cause))
        return yield* Effect.failCause(check.cause);
      if (Exit.isSuccess(check) && check.value) {
        yield* store.recordInterrupted({ ...j, run });
      } else if (progress.attempts >= maxStopAttempts) {
        const detail = run
          ? "Could not confirm that run " + run + " stopped. It may still be running."
          : "Could not confirm whether the member run stopped. It may still be running.";
        yield* store.giveUpStop(j, detail);
        yield* Effect.logError("Super room stop could not be confirmed", {
          deliveryId: id,
          run,
          attempts: progress.attempts,
          ...(Exit.isFailure(check) ? { error: Cause.pretty(check.cause) } : {}),
        });
      } else {
        progress.attempts++;
        stopAttempts.set(id, progress);
        return;
      }
      stopAttempts.delete(id);
    });
    const tick = Effect.gen(function* () {
      yield* automation.awaitRelease;
      const jobs = yield* store.pending;
      if (!jobs.length) {
        if ((yield* store.hasReadyOutbox).length) yield* Effect.sleep("1 second");
        else yield* Queue.take(wake);
        return;
      }
      yield* Effect.forEach(
        jobs,
        (j) =>
          Effect.gen(function* () {
            yield* store.checked(j);
            if (j.stopping) yield* reconcileStop(j);
            else if (j.run) yield* observe(j, RunId.make(j.run));
            else yield* start(j).pipe(Effect.catch((e) => store.fail(j, describe(e))));
          }).pipe(
            Effect.catchCause((c) =>
              Effect.logError("Super room delivery could not be reconciled", c),
            ),
          ),
        { concurrency: 4, discard: true },
      );
      yield* Effect.sleep("1 second");
    });
    yield* forkParked(
      Effect.forever(
        tick.pipe(
          Effect.catchCause((c) =>
            Effect.logError("Super room worker could not reconcile", c).pipe(
              Effect.andThen(Effect.sleep("5 seconds")),
            ),
          ),
        ),
      ),
    );
    return SuperRoomService.of({
      directory: SubscriptionRef.changes(roomChanges).pipe(
        Stream.mapEffect(() => store.directory),
        Stream.mapError(storageError),
      ),
      read: Effect.fn("SuperRoomService.read")(function* (
        p: ProjectId,
        before?: number,
        roomId?: string,
      ) {
        const providers = yield* directory(p);
        const room = yield* store.read(p, before, roomId);
        if (!room)
          return {
            enabled: true,
            limit: 2,
            members: [],
            messages: [],
            deliveries: [],
            turnActive: false,
            outbox: [],
            providers,
          };
        const deliveries = yield* Effect.forEach(
          room.deliveries,
          ({ previewRun, ...delivery }) =>
            Effect.gen(function* () {
              if (!previewRun || !delivery.threadId) return delivery;
              const records = yield* threads
                .getThreadRecords(delivery.threadId, ["runs", "turnItems"], {
                  runIds: [RunId.make(previewRun)],
                  turnItemRunId: RunId.make(previewRun),
                  turnItemTypes: ["assistant_message"],
                })
                .pipe(Effect.orElseSucceed(() => null));
              if (records?.runs.find((run) => run.id === previewRun)?.status === "queued") {
                return { ...delivery, state: "queued" as const };
              }
              const item = records?.turnItems.findLast(
                (i) =>
                  i.type === "assistant_message" &&
                  i.phase !== "commentary" &&
                  i.delivery !== "async",
              );
              if (item?.type !== "assistant_message") return delivery;
              const member = room.members.find((m) => m.handle === delivery.handle);
              const ambiguousReasoning = /minimax/i.test(
                delivery.handle + " " + (member?.modelSelection.model ?? ""),
              );
              const preview = publicRoomPreview(item.text, item.streaming, ambiguousReasoning);
              return preview ? { ...delivery, preview } : delivery;
            }),
          { concurrency: 4 },
        );
        return { ...room, providers, deliveries };
      }, Effect.mapError(storageError)),
      change: Effect.fn("SuperRoomService.change")((p, c, roomId) =>
        directory(p).pipe(
          Effect.flatMap((providers) => store.change(p, c, providers, roomId)),
          Effect.tap(() => SubscriptionRef.update(roomChanges, (version) => version + 1)),
          Effect.tap(() => Queue.offer(wake, undefined)),
          Effect.mapError(storageError),
        ),
      ),
    });
  }),
);
