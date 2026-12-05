/**
 * Approval handoffs a person answers in a GOAT client, bound to the exact change they approve:
 * the continuation arguments are stored encrypted and compared by HMAC, so an approval for one
 * device, key or launch never authorizes another.
 *
 * @module ApprovalHandoffs
 */
import {
  OrchestratorMcpFailure,
  TurnItemId,
  type HandoffSummary,
  type ProviderInstanceId,
  type ThreadId,
} from "@goat/contracts";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as SqlClient from "effect/sql/SqlClient";

import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as ThreadManagement from "../orchestration-v2/ThreadManagementService.ts";
import { approvalUsed, consumeApproval, markApprovalUsed } from "./approvalConsumption.ts";
import { withdrawApprovalWake } from "./approvalWakeWithdraw.ts";
import * as Handoffs from "./Handoffs.ts";

type Binding = Readonly<Record<string, unknown>>;
const invalid = (message: string) =>
  new OrchestratorMcpFailure({ code: "invalid_request", message });

export class ApprovalHandoffs extends Context.Service<
  ApprovalHandoffs,
  {
    readonly request: (input: {
      readonly threadId: ThreadId;
      readonly providerInstanceId?: ProviderInstanceId;
      readonly targetPath: string;
      readonly title: string;
      readonly reason: string;
      /** Shown only to the person reviewing it. */
      readonly location: string;
      readonly binding: Binding;
      readonly expiresAt: DateTime.Utc;
    }) => Effect.Effect<HandoffSummary, OrchestratorMcpFailure>;
    /** Close a request-owned card if the call ends before the person answers. */
    readonly cancelPending: (threadId: ThreadId, handoffId: TurnItemId) => Effect.Effect<void>;
    /** Succeeds only for an unexpired approval a person gave to exactly this change. */
    readonly verify: (input: {
      readonly threadId: ThreadId;
      readonly handoffId: string;
      readonly waitUntil?: DateTime.Utc;
      readonly targetPath: string;
      readonly binding: Binding;
    }) => Effect.Effect<void, OrchestratorMcpFailure>;
    /**
     * Records that the approved change happened, after which the approval covers nothing. With
     * `once`, an approval already used is refused (a change that starts as it is used). An
     * "approved" wake still waiting in the queue is withdrawn: its "call again" would only fail.
     */
    readonly markUsed: (input: {
      readonly threadId: ThreadId;
      readonly handoffId: string;
      readonly action: string;
      readonly once?: boolean;
    }) => Effect.Effect<void, OrchestratorMcpFailure>;
  }
>()("goat/handoffs/ApprovalHandoffs") {}

const make = Effect.gen(function* () {
  const handoffs = yield* Handoffs.Handoffs;
  const threads = yield* ThreadManagement.ThreadManagementService;
  const environment = yield* ServerEnvironment.ServerEnvironment;
  const sql = yield* SqlClient.SqlClient;

  const request: ApprovalHandoffs["Service"]["request"] = Effect.fn("ApprovalHandoffs.request")(
    function* (input) {
      const records = yield* threads
        .getThreadRecords(input.threadId, ["runs"])
        .pipe(Effect.mapError(() => invalid("The asking thread was not found.")));
      const run = ThreadManagement.latestActiveRun(records);
      if (run === undefined || run.rootNodeId === null)
        return yield* new OrchestratorMcpFailure({
          code: "parent_not_active",
          message: "Ask from a running turn of this thread.",
        });
      return yield* handoffs
        .create({
          kind: "approval",
          title: input.title,
          reason: input.reason,
          requestedBy: {
            threadId: input.threadId,
            providerInstanceId: input.providerInstanceId ?? records.thread.providerInstanceId,
            path: input.targetPath,
          },
          target: { environmentId: yield* environment.getEnvironmentId, path: input.targetPath },
          runId: run.id,
          nodeId: run.rootNodeId,
          human: { location: input.location },
          args: input.binding,
          expiresAt: input.expiresAt,
        })
        .pipe(
          Effect.mapError((error) =>
            error.reason === "limit_reached"
              ? invalid(error.message)
              : new OrchestratorMcpFailure({ code: "orchestration_error", message: error.message }),
          ),
        );
    },
  );

  const verify: ApprovalHandoffs["Service"]["verify"] = Effect.fn("ApprovalHandoffs.verify")(
    function* (input) {
      const read = handoffs
        .read({ threadId: input.threadId, handoffId: TurnItemId.make(input.handoffId) })
        .pipe(Effect.mapError(() => invalid("That approval was not asked by this thread.")));
      let handoff = yield* read;
      if (
        handoff.target.path !== input.targetPath ||
        !(yield* handoffs.matchesArgs(handoff, input.binding))
      )
        return yield* invalid(
          "That approval does not cover this change. Call again without that approval id to request a new one.",
        );
      while (input.waitUntil && (handoff.state === "pending" || handoff.state === "opened")) {
        if (DateTime.toEpochMillis(yield* DateTime.now) >= DateTime.toEpochMillis(input.waitUntil))
          break;
        yield* Effect.sleep("1 second");
        handoff = yield* read;
      }
      if (handoff.state === "pending" || handoff.state === "opened")
        return yield* invalid("That approval is still open; call again once a person answers it.");
      if (handoff.state !== "completed" || handoff.actor.type !== "client")
        return yield* invalid("That approval was not given.");
      const now = yield* DateTime.now;
      if (
        handoff.expiresAt !== null &&
        DateTime.toEpochMillis(handoff.expiresAt) <= DateTime.toEpochMillis(now)
      )
        return yield* invalid(
          "That approval expired. Call again without that approval id to ask again.",
        );
      if (
        yield* approvalUsed(input.handoffId).pipe(Effect.provideService(SqlClient.SqlClient, sql))
      )
        return yield* invalid("That approval was already used.");
    },
  );

  const markUsed: ApprovalHandoffs["Service"]["markUsed"] = Effect.fn("ApprovalHandoffs.markUsed")(
    function* (input) {
      // Taking turns with the wake reactor: a wake sent before this use is still queued behind
      // the asking turn and is withdrawn here; one checked after it is never sent.
      yield* handoffs.serializeApprovalWake(
        Effect.gen(function* () {
          yield* (input.once === true ? consumeApproval : markApprovalUsed)(
            input.handoffId,
            input.action,
          ).pipe(Effect.provideService(SqlClient.SqlClient, sql));
          // A failed withdrawal is retried by the wake reactor's reconcile.
          yield* withdrawApprovalWake(threads, {
            threadId: input.threadId,
            handoffId: TurnItemId.make(input.handoffId),
          }).pipe(
            Effect.catchCause((cause) =>
              Effect.logWarning("approval wake was not withdrawn", { cause }),
            ),
          );
        }),
      );
    },
  );

  const cancelPending: ApprovalHandoffs["Service"]["cancelPending"] = (threadId, handoffId) =>
    handoffs.cancelPending({ threadId, handoffId }, "The computer use request has ended.").pipe(
      Effect.asVoid,
      Effect.catchCause((cause) =>
        Effect.logWarning("Could not close the approval card", { cause }),
      ),
    );
  return ApprovalHandoffs.of({ request, verify, markUsed, cancelPending });
});

export const layer = Layer.effect(ApprovalHandoffs, make);
