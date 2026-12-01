// @effect-diagnostics nodeBuiltinImport:off -- the register child is a plain argv spawn, never a shell.
import * as NodeChildProcess from "node:child_process";

import { encodeKey32 } from "@goat/pen-protocol/service";
import { guardChild } from "@goat/shared/errorGuards";
import * as Context from "effect/Context";
import * as Data from "effect/Data";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import type * as Scope from "effect/Scope";
import * as Semaphore from "effect/Semaphore";

import { PEN_SERVICE_NAME } from "./penHandshake.ts";

/** How long the child may take to answer; Pen bounds its own control writes at 5 s. */
const PEN_REGISTER_DEADLINE = Duration.seconds(10);
const PEN_CONTROL_OP_DEADLINE = Duration.seconds(5);
const READY_CAP = 128;
const OP_LINE_CAP = 4096;
const ANSWER_LINE_CAP = 64 * 1024;
const STDERR_TAIL = 2048;
/** Matches `serviceReplaced` in `apps/pen/internal/cli/svcregister.go`. */
const SERVICE_REPLACED_EXIT_CODE = 3;
const REGISTERED = new RegExp(
  `^pen-service v1 registered ${PEN_SERVICE_NAME} ([a-z2-7]{1,64})$`,
  "u",
);

export class PenRegistrationError extends Data.TaggedError("PenRegistrationError")<{
  readonly reason: string;
}> {}

export interface PenRegistrationClient {
  readonly id: string;
  readonly noisePub: string;
}

export type PenRegistrationEvent =
  | { readonly t: "invite-burned"; readonly id: string }
  | { readonly t: "invite-exhausted"; readonly id: string };

export interface PenRegistrationControls {
  readonly setClients: (input: {
    readonly gen: number;
    readonly clients: ReadonlyArray<PenRegistrationClient>;
  }) => Effect.Effect<void, PenRegistrationError>;
  readonly setInvite: (input: {
    readonly id: string;
    readonly psk: string;
    readonly expiresAt: number;
  }) => Effect.Effect<void, PenRegistrationError>;
  readonly cancelInvite: (input: {
    readonly id: string;
  }) => Effect.Effect<void, PenRegistrationError>;
}

export interface PenRegistration extends Partial<PenRegistrationControls> {
  readonly id: string;
  /** Completes when Pen no longer holds this registration (released, replaced or the daemon gone). */
  readonly lost: Deferred.Deferred<void>;
  /** True when `pen service register` exited with code 3 because another server took the service name. */
  readonly wasReplaced?: () => boolean;
}

export interface PenRegisterInput {
  readonly executablePath: string;
  readonly stateDir: string;
  readonly port: number;
  readonly key: Uint8Array;
  readonly onEvent?: (event: PenRegistrationEvent) => void;
}

const isPlainObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const encodeControlPayload = Schema.encodeSync(Schema.fromJsonString(Schema.Unknown));

/**
 * Holds this GOAT's registration as Pen's "goat" service for as long as the scope lives
 * (pen-protocol CONTRACT "Registration"). K goes to the child's stdin only; the child's whole
 * environment is PEN_HOME, the pinned state folder, because `pen service register` takes no --home.
 */
export class PenRegistrar extends Context.Service<
  PenRegistrar,
  {
    readonly register: (
      input: PenRegisterInput,
    ) => Effect.Effect<PenRegistration, PenRegistrationError, Scope.Scope>;
  }
>()("goat/pen/PenRegistrar") {}

export const register = Effect.fn("PenRegistrar.register")(function* (input: PenRegisterInput) {
  const registered = yield* Deferred.make<string, PenRegistrationError>();
  const lost = yield* Deferred.make<void>();
  const opLock = yield* Semaphore.make(1);
  let stderr = "";
  let closed = false;
  let replaced = false;
  let pendingOp: Deferred.Deferred<Record<string, unknown>, PenRegistrationError> | undefined;

  const failPendingOp = (reason: string) => {
    const waiter = pendingOp;
    if (waiter === undefined) return;
    pendingOp = undefined;
    Deferred.doneUnsafe(waiter, Effect.fail(new PenRegistrationError({ reason })));
  };

  const fail = (reason: string) => {
    closed = true;
    const message = stderr.trim() || reason;
    Deferred.doneUnsafe(registered, Effect.fail(new PenRegistrationError({ reason: message })));
    failPendingOp(message);
    Deferred.doneUnsafe(lost, Effect.void);
  };

  const child = yield* Effect.acquireRelease(
    Effect.sync(() => {
      const proc = guardChild(
        NodeChildProcess.spawn(
          input.executablePath,
          ["service", "register", PEN_SERVICE_NAME, "--port", String(input.port)],
          {
            shell: false,
            stdio: ["pipe", "pipe", "pipe"],
            env: { PEN_HOME: input.stateDir },
            windowsHide: true,
          },
        ),
        (error) => fail(`pen did not start: ${error.message}`),
        () => {},
      );
      let ready = false;
      let stdoutBuf = Buffer.alloc(0);

      const handleControlLine = (rawLine: string) => {
        if (rawLine.length === 0) return;
        let parsed: unknown;
        try {
          parsed = JSON.parse(rawLine);
        } catch {
          failPendingOp("pen answered with invalid control JSON");
          return;
        }
        if (!isPlainObject(parsed) || typeof parsed.t !== "string") {
          failPendingOp("pen answered with an unexpected control object");
          return;
        }
        if (parsed.t === "invite-burned" || parsed.t === "invite-exhausted") {
          if (typeof parsed.id === "string") {
            input.onEvent?.({ t: parsed.t, id: parsed.id });
          }
          return;
        }
        const waiter = pendingOp;
        if (waiter !== undefined) {
          pendingOp = undefined;
          Deferred.doneUnsafe(waiter, Effect.succeed(parsed));
        }
      };

      proc.stdout?.on("data", (chunk: Buffer) => {
        stdoutBuf = Buffer.concat([stdoutBuf, chunk]);
        while (stdoutBuf.length > 0) {
          const lf = stdoutBuf.indexOf(0x0a);
          if (!ready) {
            if (lf === -1 && stdoutBuf.length < READY_CAP) return;
            const head = lf === -1 ? "" : stdoutBuf.subarray(0, lf).toString("latin1");
            const match = lf === -1 || lf >= READY_CAP ? null : REGISTERED.exec(head);
            if (match?.[1] === undefined) {
              stdoutBuf = Buffer.alloc(0);
              fail("pen answered something other than its registered line");
              return;
            }
            ready = true;
            stdoutBuf = stdoutBuf.subarray(lf + 1);
            Deferred.doneUnsafe(registered, Effect.succeed(match[1]));
            continue;
          }
          if (lf === -1) {
            if (stdoutBuf.length > ANSWER_LINE_CAP) {
              stdoutBuf = Buffer.alloc(0);
              fail("pen answered with an oversized control line");
            }
            return;
          }
          if (lf > ANSWER_LINE_CAP) {
            stdoutBuf = Buffer.alloc(0);
            fail("pen answered with an oversized control line");
            return;
          }
          const line = stdoutBuf.subarray(0, lf).toString("utf8");
          stdoutBuf = stdoutBuf.subarray(lf + 1);
          handleControlLine(line);
        }
      });

      proc.stderr?.on("data", (chunk: Buffer) => {
        stderr = (stderr + chunk.toString("utf8")).slice(-STDERR_TAIL);
      });
      proc.stdin?.on("error", (error) => {
        failPendingOp(`pen control write failed: ${error.message}`);
      });
      proc.once("exit", (code) => {
        if (code === SERVICE_REPLACED_EXIT_CODE) replaced = true;
        fail(`pen service register exited with code ${code}`);
      });
      proc.stdin?.write(`${encodeKey32(input.key)}\n`);
      return proc;
    }),
    (proc) =>
      Effect.sync(() => {
        closed = true;
        failPendingOp("pen registration was released");
        proc.stdin?.end();
        if (proc.exitCode === null && proc.signalCode === null) proc.kill();
      }),
  );

  const id = yield* Deferred.await(registered).pipe(
    Effect.timeoutOrElse({
      duration: PEN_REGISTER_DEADLINE,
      orElse: () =>
        Effect.fail(new PenRegistrationError({ reason: "pen did not register GOAT in time" })),
    }),
  );

  const sendOp = (
    payload: Record<string, unknown>,
    expectedType: "clients" | "invite" | "invite-cancelled",
  ): Effect.Effect<void, PenRegistrationError> =>
    opLock.withPermits(1)(
      Effect.gen(function* () {
        if (closed || child.stdin === null || child.stdin.destroyed || !child.stdin.writable) {
          return yield* new PenRegistrationError({ reason: "pen registration is closed" });
        }
        const line = `${encodeControlPayload(payload)}\n`;
        if (Buffer.byteLength(line, "utf8") > OP_LINE_CAP) {
          return yield* new PenRegistrationError({
            reason: "pen control op exceeds the 4096-byte line cap",
          });
        }
        const waiter = yield* Deferred.make<Record<string, unknown>, PenRegistrationError>();
        pendingOp = waiter;
        const written = yield* Effect.sync(() => {
          try {
            child.stdin?.write(line, (error) => {
              if (error) {
                Deferred.doneUnsafe(
                  waiter,
                  Effect.fail(
                    new PenRegistrationError({
                      reason: `pen control write failed: ${error.message}`,
                    }),
                  ),
                );
              }
            });
            return true;
          } catch (error) {
            const message = error instanceof Error ? error.message : String(error);
            Deferred.doneUnsafe(
              waiter,
              Effect.fail(
                new PenRegistrationError({ reason: `pen control write failed: ${message}` }),
              ),
            );
            return false;
          }
        });
        const answer = yield* Deferred.await(waiter).pipe(
          Effect.timeoutOrElse({
            duration: PEN_CONTROL_OP_DEADLINE,
            orElse: () =>
              Effect.sync(() => {
                if (pendingOp === waiter) pendingOp = undefined;
                fail("pen control op timed out");
                child.stdin?.end();
                if (child.exitCode === null && child.signalCode === null) child.kill();
              }).pipe(
                Effect.andThen(
                  Effect.fail(new PenRegistrationError({ reason: "pen control op timed out" })),
                ),
              ),
          }),
          Effect.ensuring(
            Effect.sync(() => {
              if (pendingOp === waiter) pendingOp = undefined;
            }),
          ),
        );
        if (!written) {
          return yield* new PenRegistrationError({ reason: "pen control write failed" });
        }
        if (answer.t === "refused") {
          const reason =
            typeof answer.reason === "string" && answer.reason.trim().length > 0
              ? answer.reason
              : "pen refused control op";
          return yield* new PenRegistrationError({ reason });
        }
        if (answer.t !== expectedType) {
          return yield* new PenRegistrationError({
            reason: `pen answered ${String(answer.t)} instead of ${expectedType}`,
          });
        }
      }),
    );

  const setClients: PenRegistrationControls["setClients"] = (params) =>
    sendOp(
      {
        op: "service.clients",
        gen: params.gen,
        clients: params.clients.map(({ id: clientId, noisePub }) => ({ id: clientId, noisePub })),
      },
      "clients",
    );

  const setInvite: PenRegistrationControls["setInvite"] = (params) =>
    sendOp(
      {
        op: "service.invite",
        id: params.id,
        psk: params.psk,
        expiresAt: params.expiresAt,
      },
      "invite",
    );

  const cancelInvite: PenRegistrationControls["cancelInvite"] = (params) =>
    sendOp(
      {
        op: "service.invite.cancel",
        id: params.id,
      },
      "invite-cancelled",
    );

  return {
    id,
    lost,
    wasReplaced: () => replaced,
    setClients,
    setInvite,
    cancelInvite,
  } satisfies PenRegistration & PenRegistrationControls;
});

export const layer = Layer.succeed(PenRegistrar, { register });
