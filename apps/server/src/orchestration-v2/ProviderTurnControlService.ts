import * as McpAppModelContext from "../mcpApps/McpAppModelContext.ts";
import * as ServerConfig from "../config.ts";
import {
  isChannelWorkerThreadId,
  MessageId,
  type ModelSelection,
  type NodeId,
  ProviderSessionId,
  ProviderThreadId,
  ProviderTurnId,
  RunAttemptId,
  ThreadId,
} from "@goat/contracts";
import type * as DateTime from "effect/DateTime";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";

import * as ProviderAdapter from "@goat/provider-core/server/ProviderAdapter";
import * as ChannelProviderInputAuthority from "../channels/channelProviderInputAuthority.ts";
import { isChannelFollowUpMessageId } from "../channels/channelIds.ts";
import * as ComputerUseLeases from "../cua/ComputerUseLeases.ts";
import * as ServerSettings from "../serverSettings.ts";
import { providerTextWithSkills } from "../skills/GoatSkillText.ts";
import * as EventSink from "./EventSink.ts";
import * as ProjectionStore from "./ProjectionStore.ts";
import * as ProviderSessionManager from "./ProviderSessionManager.ts";

export class ProviderTurnControlError extends Schema.TaggedError<ProviderTurnControlError>()(
  "ProviderTurnControlError",
  {
    threadId: ThreadId,
    operation: Schema.Literals(["interrupt", "restart", "steer"]),
    providerTurnId: ProviderTurnId,
    missedBeforeSubmit: Schema.optional(Schema.Boolean),
    reason: Schema.optional(Schema.Literal("tracking-unavailable")),
    steerDeclined: Schema.optional(Schema.Boolean),
    /** The provider never confirmed the stop; Force stop is the way out. */
    unresponsive: Schema.optional(Schema.Boolean),
    cause: Schema.optional(Schema.Defect()),
  },
) {}

const isProviderTurnControlError = Schema.is(ProviderTurnControlError);

export interface ProviderTurnControlServiceV2Shape {
  readonly applyThreadTitle: (input: {
    readonly threadId: ThreadId;
    readonly title: string;
  }) => Effect.Effect<
    void,
    | ProjectionStore.ProjectionStoreV2Error
    | ProviderSessionManager.ProviderSessionManagerV2Error
    | ProviderAdapter.ProviderAdapterV2Error
  >;
  readonly interrupt: (input: {
    readonly subagent?: {
      readonly id: NodeId;
      readonly nativeTaskId: string;
      readonly requestedAt?: DateTime.Utc;
    };
    readonly threadId: ThreadId;
    readonly providerSessionId: ProviderSessionId;
    readonly providerThreadId: ProviderThreadId;
    readonly providerTurnId: ProviderTurnId;
  }) => Effect.Effect<
    void | ProviderAdapter.ProviderAdapterV2SubagentOutcome,
    ProviderTurnControlError
  >;
  readonly steer: (input: {
    readonly threadId: ThreadId;
    readonly providerSessionId: ProviderSessionId;
    readonly providerThreadId: ProviderThreadId;
    readonly providerTurnId: ProviderTurnId;
    readonly messageId: MessageId;
    readonly modelSelection?: ModelSelection | undefined;
  }) => Effect.Effect<void, ProviderTurnControlError>;
  readonly interruptAndAwaitTerminal: (input: {
    readonly threadId: ThreadId;
    readonly providerSessionId: ProviderSessionId;
    readonly replacementProviderSessionId?: ProviderSessionId;
    readonly providerThreadId: ProviderThreadId;
    readonly providerTurnId: ProviderTurnId;
    readonly interruptedAttemptId: RunAttemptId;
    readonly requestRuntimeRestart?: boolean;
  }) => Effect.Effect<void, ProviderTurnControlError>;
}

export class ProviderTurnControlServiceV2 extends Context.Service<
  ProviderTurnControlServiceV2,
  ProviderTurnControlServiceV2Shape
>()("goat/orchestration-v2/ProviderTurnControlService/ProviderTurnControlServiceV2") {}

export const layer: Layer.Layer<
  ProviderTurnControlServiceV2,
  never,
  | ProjectionStore.ProjectionStoreV2
  | ProviderSessionManager.ProviderSessionManagerV2
  | EventSink.EventSinkV2
  | McpAppModelContext.McpAppModelContext
> = Layer.effect(
  ProviderTurnControlServiceV2,
  Effect.gen(function* () {
    const projections = yield* ProjectionStore.ProjectionStoreV2;
    const sessions = yield* ProviderSessionManager.ProviderSessionManagerV2;
    const eventSink = yield* EventSink.EventSinkV2;
    const mcpAppModelContext = yield* McpAppModelContext.McpAppModelContext;
    const computerUse = yield* Effect.serviceOption(ComputerUseLeases.ComputerUseLeases);
    // Optional so test assemblies without settings still build; then no built-in skill is sent.
    const settings = yield* Effect.serviceOption(ServerSettings.ServerSettingsService);
    const config = yield* Effect.serviceOption(ServerConfig.ServerConfig);
    const channelInputAuthority = yield* Effect.serviceOption(
      ChannelProviderInputAuthority.ChannelProviderInputAuthority,
    );
    // Stop reaches the screen first: the driver transport dies before the provider is asked.
    const stopComputerUse = (threadId: ThreadId) =>
      Option.isSome(computerUse) ? computerUse.value.stop(threadId) : Effect.void;

    const load = Effect.fn("ProviderTurnControlService.load")(function* (input: {
      readonly threadId: ThreadId;
      readonly providerSessionId: ProviderSessionId;
      readonly replacementProviderSessionId?: ProviderSessionId;
      readonly providerThreadId: ProviderThreadId;
      readonly providerTurnId: ProviderTurnId;
      readonly operation: "interrupt" | "restart" | "steer";
      readonly messageId?: MessageId;
    }) {
      const context = yield* projections.getProviderControlContext(input.threadId, input);
      const { providerThread, providerTurn } = context;
      const targetsRecordedSession = providerThread?.providerSessionId === input.providerSessionId;
      const targetsCommittedReplacement =
        input.operation === "restart" &&
        input.replacementProviderSessionId !== undefined &&
        providerThread?.providerSessionId === input.replacementProviderSessionId;
      if (
        providerThread === undefined ||
        providerTurn === undefined ||
        (!targetsRecordedSession && !targetsCommittedReplacement) ||
        providerTurn.providerThreadId !== providerThread.id
      ) {
        return yield* new ProviderTurnControlError({
          threadId: input.threadId,
          operation: input.operation,
          providerTurnId: input.providerTurnId,
          cause: "The recorded provider execution target is no longer valid.",
        });
      }
      // A restart-session command commits the replacement binding before its
      // process-bound effect runs. The old live runtime must still receive
      // the interrupt, but only when the projection matches the exact
      // replacement captured by that same durable effect.
      const interruptProviderThread = targetsRecordedSession
        ? providerThread
        : { ...providerThread, providerSessionId: input.providerSessionId };
      if (providerTurn.status !== "running") {
        if (input.operation === "steer") {
          return yield* new ProviderTurnControlError({
            threadId: input.threadId,
            operation: "steer",
            providerTurnId: input.providerTurnId,
            missedBeforeSubmit: providerTurn.status === "completed",
            cause: "The provider turn ended before the steering message was delivered.",
          });
        }
        return {
          context,
          providerThread: interruptProviderThread,
          providerTurn,
          session: Option.none(),
        };
      }
      if (providerTurn.survivingRestart !== undefined && input.operation !== "interrupt") {
        return yield* new ProviderTurnControlError({
          threadId: input.threadId,
          operation: input.operation,
          providerTurnId: input.providerTurnId,
          cause:
            "This Codex turn is still running from before the server restarted. Stop it or wait for it to finish before steering.",
        });
      }
      const session = yield* sessions.get(input.providerSessionId);
      if (Option.isNone(session)) {
        if (input.operation === "interrupt" && providerThread.cloudTask !== undefined) {
          return yield* new ProviderTurnControlError({
            threadId: input.threadId,
            operation: "interrupt",
            providerTurnId: input.providerTurnId,
            reason: "tracking-unavailable",
            cause:
              "Cloud tracking is unavailable. Remote work may continue; retry after tracking attaches.",
          });
        }
        // Interrupt/restart against a already-released session must not fail
        // the durable effect (and retry 5x). The turn may still look running
        // in projection until recovery/finalization; there is no live adapter
        // to interrupt.
        if (input.operation === "interrupt" || input.operation === "restart") {
          yield* Effect.logWarning(
            "Provider interrupt/restart found no live session; treating as already stopped",
            {
              threadId: input.threadId,
              operation: input.operation,
              providerSessionId: input.providerSessionId,
              providerTurnId: input.providerTurnId,
              providerTurnStatus: providerTurn.status,
            },
          );
          return {
            context,
            providerThread: interruptProviderThread,
            providerTurn,
            session: Option.none(),
          };
        }
        return yield* new ProviderTurnControlError({
          threadId: input.threadId,
          operation: input.operation,
          providerTurnId: input.providerTurnId,
          cause: `Provider session ${input.providerSessionId} is not active.`,
        });
      }
      return { context, providerThread: interruptProviderThread, providerTurn, session };
    });

    return ProviderTurnControlServiceV2.of({
      applyThreadTitle: Effect.fn("ProviderTurnControlService.applyThreadTitle")(function* (input) {
        const { thread, providerThreads } = yield* projections.getThreadRecords(input.threadId, [
          "providerThreads",
        ]);
        const providerThread = providerThreads.find(
          (item) => item.id === thread.activeProviderThreadId,
        );
        if (!providerThread?.providerSessionId) return;
        const session = yield* sessions.get(providerThread.providerSessionId);
        if (Option.isNone(session) || session.value.applyThreadTitle === undefined) return;
        yield* session.value.applyThreadTitle({ providerThread, title: input.title });
      }),
      interrupt: Effect.fn("ProviderTurnControlService.interrupt")(
        function* (input) {
          if (input.subagent === undefined) yield* stopComputerUse(input.threadId);
          const loaded = yield* load({ ...input, operation: "interrupt" });
          const session = Option.isSome(loaded.session)
            ? loaded.session
            : yield* sessions.get(input.providerSessionId);
          if (Option.isNone(session)) {
            if (loaded.providerTurn.survivingRestart !== undefined) {
              return yield* new ProviderTurnControlError({
                threadId: input.threadId,
                operation: "interrupt",
                providerTurnId: input.providerTurnId,
                cause: "The Codex session is unavailable; GOAT cannot confirm the turn stopped.",
              });
            }
            if (loaded.providerThread.cloudTask !== undefined) {
              return yield* new ProviderTurnControlError({
                threadId: input.threadId,
                operation: "interrupt",
                providerTurnId: input.providerTurnId,
                reason: "tracking-unavailable",
                cause:
                  "Cloud tracking is unavailable. Remote work may continue; retry after tracking attaches.",
              });
            }
            if (input.subagent !== undefined) {
              return yield* new ProviderTurnControlError({
                threadId: input.threadId,
                operation: "interrupt",
                providerTurnId: input.providerTurnId,
                cause: "No live provider session can confirm this subagent's outcome.",
              });
            }
            return;
          }
          if (input.subagent !== undefined) {
            if (session.value.stopSubagent === undefined) {
              return yield* new ProviderTurnControlError({
                threadId: input.threadId,
                operation: "interrupt",
                providerTurnId: input.providerTurnId,
                cause: "The provider does not support stopping a native subagent.",
              });
            }
            return yield* session.value.stopSubagent({
              providerThread: loaded.providerThread,
              nativeTaskId: input.subagent.nativeTaskId,
              ...(input.subagent.requestedAt === undefined
                ? {}
                : { requestedAt: input.subagent.requestedAt }),
            });
          }
          // Settled turns still reach adapters, which alone know whether background work remains.
          yield* session.value
            .interruptTurn({
              providerThread: loaded.providerThread,
              providerTurnId: loaded.providerTurn.id,
              requestRuntimeRestart: true,
            })
            .pipe(
              Effect.catchTags({
                ProviderAdapterInterruptTimeoutError: (cause) =>
                  Effect.fail(
                    new ProviderTurnControlError({
                      threadId: input.threadId,
                      operation: "interrupt",
                      providerTurnId: input.providerTurnId,
                      unresponsive: true,
                      cause,
                    }),
                  ),
              }),
            );
          // Cloud acknowledgement requests cancellation; its observer owns terminal settlement.
          if (loaded.providerThread.cloudTask !== undefined) return;
          if (loaded.providerTurn.status === "running") {
            const afterSequence = yield* eventSink.latestSequence({ threadId: input.threadId });
            const { runAttemptId } = loaded.providerTurn;
            const isSettled = projections
              .getProviderControlContext(input.threadId, {
                providerThreadId: input.providerThreadId,
                providerTurnId: input.providerTurnId,
                ...(runAttemptId === null ? {} : { attemptId: runAttemptId }),
              })
              .pipe(
                Effect.map(
                  ({ providerTurn, attempt }) =>
                    providerTurn?.status !== "running" && attempt?.status !== "running",
                ),
              );
            yield* Effect.gen(function* () {
              if (yield* isSettled) return;
              const settled = yield* eventSink
                .stream({ threadId: input.threadId, afterSequence })
                .pipe(
                  Stream.filter(
                    ({ event }) =>
                      event.type === "provider-turn.updated" ||
                      event.type === "run-attempt.updated",
                  ),
                  Stream.mapEffect(() => isSettled),
                  Stream.filter(Boolean),
                  Stream.runHead,
                );
              if (Option.isNone(settled))
                return yield* new ProviderTurnControlError({
                  threadId: input.threadId,
                  operation: "interrupt",
                  providerTurnId: input.providerTurnId,
                  cause: "The persisted settlement event stream ended before Stop.",
                });
            }).pipe(Effect.timeoutOption("2 seconds"));
          }
        },
        (effect, input) =>
          effect.pipe(
            Effect.mapError((cause) =>
              isProviderTurnControlError(cause)
                ? cause
                : new ProviderTurnControlError({
                    threadId: input.threadId,
                    operation: "interrupt",
                    providerTurnId: input.providerTurnId,
                    cause,
                  }),
            ),
          ),
      ),
      interruptAndAwaitTerminal: Effect.fn("ProviderTurnControlService.interruptAndAwaitTerminal")(
        function* (input) {
          yield* stopComputerUse(input.threadId);
          const loaded = yield* load({ ...input, operation: "restart" });
          if (Option.isNone(loaded.session)) {
            // Without a live adapter, no terminal event can arrive; proceed to detach/start without polling.
            if (loaded.providerTurn.status === "running") {
              yield* Effect.logWarning(
                "Provider restart interrupt skipped; no live session for a still-projected running turn",
                {
                  threadId: input.threadId,
                  providerSessionId: input.providerSessionId,
                  providerTurnId: input.providerTurnId,
                },
              );
            }
            return;
          }

          const session = loaded.session.value;
          yield* Effect.gen(function* () {
            const afterSequence = yield* eventSink.latestSequence({ threadId: input.threadId });
            const readTerminal = Effect.fn("ProviderTurnControlService.readRestartTerminal")(
              function* () {
                const { providerTurn, attempt } = yield* projections.getProviderControlContext(
                  input.threadId,
                  {
                    providerThreadId: input.providerThreadId,
                    providerTurnId: input.providerTurnId,
                    attemptId: input.interruptedAttemptId,
                  },
                );
                return (
                  providerTurn !== undefined &&
                  providerTurn.status !== "running" &&
                  attempt !== undefined &&
                  attempt.status !== "running"
                );
              },
            );
            yield* session.interruptTurn({
              providerThread: loaded.providerThread,
              providerTurnId: loaded.providerTurn.id,
              ...(input.requestRuntimeRestart === true ? { requestRuntimeRestart: true } : {}),
            });
            if (yield* readTerminal()) return;
            const terminal = yield* eventSink
              .stream({
                threadId: input.threadId,
                afterSequence,
                bounded: true,
              })
              .pipe(
                Stream.filter(
                  ({ event }) =>
                    (event.type === "provider-turn.updated" &&
                      event.payload.id === input.providerTurnId &&
                      event.payload.status !== "running") ||
                    (event.type === "run-attempt.updated" &&
                      event.payload.id === input.interruptedAttemptId &&
                      event.payload.status !== "running"),
                ),
                Stream.mapEffect(() => readTerminal()),
                Stream.filter((terminal) => terminal),
                Stream.runHead,
              );
            if (Option.isNone(terminal))
              return yield* new ProviderTurnControlError({
                threadId: input.threadId,
                operation: "restart",
                providerTurnId: input.providerTurnId,
                cause: "The persisted terminal event stream ended before restart.",
              });
          }).pipe(
            Effect.timeoutOrElse({
              duration: "30 seconds",
              orElse: () =>
                new ProviderTurnControlError({
                  threadId: input.threadId,
                  operation: "restart",
                  providerTurnId: input.providerTurnId,
                  cause: "Provider terminal state could not be confirmed before restart.",
                }),
            }),
          );
        },
        (effect, input) =>
          effect.pipe(
            Effect.mapError((cause) =>
              isProviderTurnControlError(cause)
                ? cause
                : new ProviderTurnControlError({
                    threadId: input.threadId,
                    operation: "restart",
                    providerTurnId: input.providerTurnId,
                    cause,
                  }),
            ),
          ),
      ),
      steer: Effect.fn("ProviderTurnControlService.steer")(
        function* (input) {
          const context = yield* projections.getProviderControlContext(input.threadId, input);
          const ownership = context.message?.delegatedCompletion;
          if (ownership !== undefined) {
            const projection = yield* projections.getThreadRecords(input.threadId, ["runs"], {
              runIds: [ownership.parentRunId],
            });
            const cohort = projection.runs.find(
              (run) => run.id === ownership.parentRunId,
            )?.delegatedCompletion;
            if (
              cohort?.disposition !== "open" ||
              cohort.delivery?.messageId !== input.messageId ||
              cohort.delivery.generation !== ownership.generation ||
              cohort.delivery.taskIds.length === 0
            )
              return;
          }
          const loaded = yield* load({ ...input, operation: "steer" });
          if (Option.isNone(loaded.session)) return;
          const { message, run } = loaded.context;
          if (message === undefined || run === undefined) {
            return yield* new ProviderTurnControlError({
              threadId: input.threadId,
              operation: "steer",
              providerTurnId: input.providerTurnId,
              cause: "The persisted steering message or target run is missing.",
            });
          }
          const text = yield* providerTextWithSkills(settings, {
            message,
            driver: loaded.session.value.driver,
            globalSkillsDir: Option.isSome(config) ? config.value.globalSkillsDir : undefined,
            project: projections
              .getThread(input.threadId)
              .pipe(Effect.map((thread) => thread.projectId)),
          });
          // Command admission precedes outbox delivery, so steering needs its own live check.
          if (
            isChannelWorkerThreadId(input.threadId) &&
            isChannelFollowUpMessageId(message.id) &&
            Option.isSome(channelInputAuthority)
          ) {
            const thread = yield* projections.getThread(input.threadId);
            const refusal = yield* channelInputAuthority
              .value(input.threadId, message.id, run.memoryGrantCeiling)
              .pipe(
                Effect.provideService(
                  ChannelProviderInputAuthority.ProviderInputRuntimeMode,
                  thread.runtimeMode,
                ),
              );
            if (refusal !== undefined) {
              return yield* new ProviderTurnControlError({
                threadId: input.threadId,
                operation: "steer",
                providerTurnId: input.providerTurnId,
                cause: refusal,
              });
            }
          }
          const appContext = yield* McpAppModelContext.forProvider(
            mcpAppModelContext,
            input.threadId,
          );
          yield* loaded.session.value
            .steerTurn({
              threadId: input.threadId,
              runId: run.id,
              providerThread: loaded.providerThread,
              providerTurnId: loaded.providerTurn.id,
              ...(appContext.length === 0 ? {} : { appContext }),
              ...(input.modelSelection === undefined
                ? {}
                : { modelSelection: input.modelSelection }),
              message: {
                messageId: message.id,
                text,
                attachments: message.attachments,
                createdBy: message.createdBy,
                creationSource: message.creationSource,
                ...(message.scheduledTaskId === undefined
                  ? {}
                  : { scheduledTaskId: message.scheduledTaskId }),
                ...(message.senderThreadId === undefined
                  ? {}
                  : { senderThreadId: message.senderThreadId }),
              },
            })
            .pipe(
              Effect.catchTags({
                ProviderAdapterSteerDeclinedError: (cause) =>
                  Effect.fail(
                    new ProviderTurnControlError({
                      threadId: input.threadId,
                      operation: "steer",
                      providerTurnId: input.providerTurnId,
                      steerDeclined: true,
                      cause,
                    }),
                  ),
              }),
            );
        },
        (effect, input) =>
          effect.pipe(
            Effect.mapError((cause) =>
              isProviderTurnControlError(cause)
                ? cause
                : new ProviderTurnControlError({
                    threadId: input.threadId,
                    operation: "steer",
                    providerTurnId: input.providerTurnId,
                    cause,
                  }),
            ),
          ),
      ),
    });
  }),
);

export const layerWithChannelAuthority = layer.pipe(
  Layer.provide(ChannelProviderInputAuthority.layer),
);

export const layerWithSkills = Layer.unwrap(
  Effect.gen(function* () {
    const config = yield* ServerConfig.ServerConfig;
    const settings = yield* ServerSettings.ServerSettingsService;
    return layerWithChannelAuthority.pipe(
      Layer.provide(
        Layer.merge(
          Layer.succeed(ServerConfig.ServerConfig, config),
          Layer.succeed(ServerSettings.ServerSettingsService, settings),
        ),
      ),
    );
  }),
);
