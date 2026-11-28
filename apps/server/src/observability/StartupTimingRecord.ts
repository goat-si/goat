import { makeAsyncRotatingFileSink } from "@goat/shared/logging";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import * as ServerConfig from "../config.ts";

const encodeLine = Schema.encodeUnknownEffect(Schema.fromJsonString(Schema.Unknown));

interface Timing {
  readonly listen: Effect.Effect<void>;
  readonly commandReady: Effect.Effect<void>;
  readonly ready: Effect.Effect<void>;
  readonly isReady: Effect.Effect<boolean>;
  readonly activationStart: Effect.Effect<void>;
  readonly firstRpc: Effect.Effect<void>;
  readonly firstMcp: Effect.Effect<void>;
  readonly phase: (name: string, ms: number) => Effect.Effect<void>;
  readonly stall: (ms: number) => Effect.Effect<void>;
}

const noop: Timing = {
  listen: Effect.void,
  commandReady: Effect.void,
  ready: Effect.void,
  isReady: Effect.succeed(false),
  activationStart: Effect.void,
  firstRpc: Effect.void,
  firstMcp: Effect.void,
  phase: () => Effect.void,
  stall: () => Effect.void,
};

export class StartupTimingRecord extends Context.Reference<Timing>(
  "goat/observability/StartupTimingRecord",
  { defaultValue: () => noop },
) {}

export const layerWith = (write: (line: string) => Effect.Effect<void>, startMs: number) =>
  Layer.effect(
    StartupTimingRecord,
    Effect.gen(function* () {
      const readySignal = yield* Deferred.make<void>();
      const record = {
        version: 1,
        listenMs: null as number | null,
        commandReadyMs: null as number | null,
        readyMs: null as number | null,
        phases: [] as Array<{ name: string; ms: number }>,
        activationStartMs: null as number | null,
        firstRpcMs: null as number | null,
        firstMcpMs: null as number | null,
        stalls60s: 0,
        maxStall60sMs: 0,
      };
      let finalized = false;
      const mark = Effect.fn("StartupTimingRecord.mark")(function* (
        key:
          | "listenMs"
          | "commandReadyMs"
          | "readyMs"
          | "activationStartMs"
          | "firstRpcMs"
          | "firstMcpMs",
      ) {
        const now = yield* Clock.currentTimeMillis;
        if (!finalized && record[key] === null) record[key] = Math.max(0, now - startMs);
      });
      const finish = (finalizedBy: "first-minute" | "shutdown") =>
        Effect.suspend(() => {
          if (finalized) return Effect.void;
          finalized = true;
          return encodeLine({
            ...record,
            finalizedBy,
          }).pipe(
            Effect.flatMap((line) => write(`${line}\n`)),
            Effect.catch((cause) => Effect.logWarning("startup timing encode failed", { cause })),
          );
        });
      yield* Effect.addFinalizer(() => finish("shutdown"));
      yield* Deferred.await(readySignal).pipe(
        Effect.andThen(Effect.sleep("60 seconds")),
        Effect.andThen(finish("first-minute")),
        Effect.forkScoped,
      );
      return StartupTimingRecord.of({
        listen: mark("listenMs"),
        commandReady: mark("commandReadyMs"),
        ready: mark("readyMs").pipe(
          Effect.andThen(Deferred.succeed(readySignal, undefined)),
          Effect.asVoid,
        ),
        isReady: Effect.sync(() => record.readyMs !== null),
        activationStart: mark("activationStartMs"),
        firstRpc: mark("firstRpcMs"),
        firstMcp: mark("firstMcpMs"),
        phase: Effect.fn("StartupTimingRecord.phase")((name, ms) =>
          Effect.sync(() => {
            if (!finalized && record.phases.length < 40) record.phases.push({ name, ms });
          }),
        ),
        stall: Effect.fn("StartupTimingRecord.stall")((ms) =>
          Effect.sync(() => {
            if (!finalized && record.readyMs !== null) {
              record.stalls60s++;
              record.maxStall60sMs = Math.max(record.maxStall60sMs, ms);
            }
          }),
        ),
      });
    }),
  );

export const layer = Layer.unwrap(
  Effect.gen(function* () {
    const config = yield* ServerConfig.ServerConfig;
    const path = yield* Path.Path;
    const now = yield* Clock.currentTimeMillis;
    const filePath = path.join(path.dirname(config.serverTracePath), "startup-timing.ndjson");
    const sink = yield* makeAsyncRotatingFileSink({
      filePath,
      maxBytes: 256 * 1024,
      maxFiles: 1,
    }).pipe(
      Effect.catch((cause) =>
        Effect.logWarning("startup timing log unavailable", { filePath, cause }).pipe(
          Effect.as(undefined),
        ),
      ),
    );
    return layerWith(
      (line) =>
        sink === undefined
          ? Effect.void
          : sink
              .write(line)
              .pipe(
                Effect.catch((cause) =>
                  Effect.logWarning("startup timing log write failed", { filePath, cause }),
                ),
              ),
      now - Math.round(process.uptime() * 1000),
    );
  }),
);

export const runStartupPhase = Effect.fn("serverRuntimeStartup.runStartupPhase")(function* <
  A,
  E,
  R,
>(phase: string, effect: Effect.Effect<A, E, R>) {
  const timing = yield* StartupTimingRecord;
  const start = yield* Clock.monotonicTimeNanos;
  if (phase === "activation") yield* timing.activationStart;
  return yield* effect.pipe(
    Effect.ensuring(
      Clock.monotonicTimeNanos.pipe(
        Effect.flatMap((end) => timing.phase(phase, Number((end - start) / 1_000_000n))),
      ),
    ),
    Effect.withSpan(`server.startup.${phase}`, { attributes: { "startup.phase": phase } }),
  );
});
