import {
  WsRpcGroup as WsBaseRpcGroup,
  WsMemoryCoreRpcGroup,
  WsHubNodesRpcGroup,
  WsMemoryAdministrationRpcGroup,
  WsMemoryImportRpcGroup,
} from "@goat2/contracts";
import { advanceQuiet } from "@goat2/shared/stallAwareQuiet";
import * as Effect from "effect/Effect";
import * as Clock from "effect/Clock";
import * as Duration from "effect/Duration";
import * as Exit from "effect/Exit";
import { RpcClient } from "effect/rpc";
import * as RpcSerialization from "effect/rpc/RpcSerialization";
import * as Schedule from "effect/Schedule";
import * as Socket from "effect/socket/Socket";

export const WsRpcGroup = WsBaseRpcGroup.merge(WsMemoryCoreRpcGroup)
  .merge(WsMemoryAdministrationRpcGroup)
  .merge(WsMemoryImportRpcGroup)
  .merge(WsHubNodesRpcGroup);

export const makeWsRpcProtocolClient = RpcClient.make(WsRpcGroup);
type RpcClientFactory = typeof makeWsRpcProtocolClient;
export type WsRpcProtocolClient =
  RpcClientFactory extends Effect.Effect<infer Client, any, any> ? Client : never;

export const PING_TIMEOUT = "15 seconds";
export const SOCKET_SILENCE_TIMEOUT = "300 seconds";

export const drainNodeIo = Effect.callback<void>((resume) => {
  const id = setImmediate(() => resume(Effect.void));
  return Effect.sync(() => clearImmediate(id));
});

type Batch = Effect.Success<Socket.Reader["pull"]>;

/**
 * The reader's batches through one pump fiber per connection. Each `pull` used to race the socket's pull against the
 * silence deadline, which forked two fibers for every inbound batch on every socket. The pump reads one batch ahead
 * at most (it parks until `pull` takes it), and `expire` fails the waiting or next `pull` without a race.
 *
 * Every hand-off checks and registers inside one callback registration: Effect may yield a fiber between any two
 * operations, so a check in one step and a registration in the next could leave a batch buffered while `pull`
 * waits, or the pump parked while nothing is buffered.
 */
export const makeReaderPump = Effect.fnUntraced(function* (reader: Socket.Reader) {
  let buffered: Batch | undefined;
  let ended: Exit.Exit<never, Socket.SocketError> | undefined;
  let waiting: ((effect: Effect.Effect<Batch, Socket.SocketError>) => void) | undefined;
  let parked: (() => void) | undefined;
  const end = (exit: Exit.Exit<never, Socket.SocketError>) => {
    if (ended !== undefined) return;
    ended = exit;
    const resume = waiting;
    waiting = undefined;
    resume?.(exit);
  };
  yield* Effect.gen(function* () {
    while (true) {
      const batch = yield* reader.pull;
      if (ended !== undefined) return;
      yield* Effect.callback<void>((wake) => {
        const resume = waiting;
        if (resume !== undefined) {
          waiting = undefined;
          resume(Effect.succeed(batch));
          wake(Effect.void);
          return;
        }
        buffered = batch;
        parked = () => wake(Effect.void);
      });
    }
  }).pipe(
    Effect.catch((error) => Effect.sync(() => end(Exit.fail(error)))),
    Effect.forkScoped,
  );
  const pull: Effect.Effect<Batch, Socket.SocketError> = Effect.callback<Batch, Socket.SocketError>((resume) => {
    const batch = buffered;
    if (batch !== undefined) {
      buffered = undefined;
      const wake = parked;
      parked = undefined;
      resume(Effect.succeed(batch));
      wake?.();
      return;
    }
    if (ended !== undefined) {
      resume(ended);
      return;
    }
    waiting = resume;
    return Effect.sync(() => {
      if (waiting === resume) waiting = undefined;
    });
  });
  return {
    pull,
    expire: (error: Socket.SocketError) => Effect.sync(() => end(Exit.fail(error))),
  };
});

export const makeWsRpcSocketProtocol = Effect.fnUntraced(function* (
  onTimeout: Effect.Effect<void>,
  slowTimeout: Duration.Duration = Duration.fromInputUnsafe(PING_TIMEOUT),
  drainIo: Effect.Effect<void> = drainNodeIo,
  pingInterval?: Duration.Input,
) {
  const socket = yield* Socket.Socket;
  const serialization = yield* RpcSerialization.RpcSerialization;
  const clock = yield* Clock.Clock;
  let generation = 0;
  // Keepalive pings go out only after a ping interval with no frame received, from the silence tick below. Effect's own
  // pinger (turned off with an infinite interval) woke every interval on every socket, busy or idle, and wrote a ping
  // whatever arrived. A frame received within the interval already shows the socket is alive.
  const pingIntervalMillis = Duration.toMillis(Duration.fromInputUnsafe(pingInterval ?? "5 seconds"));
  let lastInboundMillis: number | undefined;
  let writePing: Effect.Effect<void> = Effect.void;
  const guardedSocket = {
    ...socket,
    writer: Effect.map(socket.writer, (writer) => {
      const ping = serialization.makeUnsafe().encode({ _tag: "Ping" });
      writePing = ping === undefined ? Effect.void : Effect.ignore(writer.write(ping));
      return writer;
    }),
    reader: Effect.gen(function* () {
      const reader = yield* socket.reader;
      const pump = yield* makeReaderPump(reader);
      let state = {
        lastActivity: generation,
        lastTick: clock.monotonicTimeNanosUnsafe(),
        quiet: 0n,
      };
      let slow = false;
      const connectedAtMillis = clock.currentTimeMillisUnsafe();
      let lastPingMillis: number | undefined;
      const slowNanos = Duration.toNanosUnsafe(slowTimeout);
      const silenceNanos = Duration.toNanosUnsafe(Duration.fromInputUnsafe(SOCKET_SILENCE_TIMEOUT));
      yield* Effect.gen(function* () {
        while (true) {
          yield* Effect.sleep("5 seconds");
          // Frames still queued behind this timer count as activity only where a decision turns on it: the tick
          // that may mark the socket slow or end it. Every other tick skips the extra I/O turn.
          const reach = state.quiet + 5_000_000_000n;
          if ((!slow && reach >= slowNanos) || reach >= silenceNanos) yield* drainIo;
          state = advanceQuiet(state, clock.monotonicTimeNanosUnsafe(), generation, 5_000_000_000n);
          if (slow && state.quiet === 0n) {
            slow = false;
            yield* Effect.annotateCurrentSpan({ "connection.slow": false });
          }
          if (!slow && state.quiet >= slowNanos) {
            slow = true;
            yield* Effect.annotateCurrentSpan({ "connection.slow": true });
            yield* Effect.logInfo("WebSocket is slow to receive frames");
          }
          const nowMillis = clock.currentTimeMillisUnsafe();
          const quietSince = Math.max(lastInboundMillis ?? connectedAtMillis, connectedAtMillis);
          if (
            nowMillis - quietSince >= pingIntervalMillis &&
            (lastPingMillis === undefined || lastPingMillis < quietSince || nowMillis - lastPingMillis >= pingIntervalMillis)
          ) {
            lastPingMillis = nowMillis;
            yield* writePing;
          }
          if (state.quiet >= silenceNanos) {
            yield* onTimeout;
            yield* pump.expire(
              new Socket.SocketError({
                reason: new Socket.SocketReadError({ cause: new Error("ping timeout") }),
              }),
            );
            return;
          }
        }
      }).pipe(
        Effect.ensuring(Effect.annotateCurrentSpan({ "connection.slow": false })),
        Effect.withSpan("environment.websocket.silence"),
        Effect.forkScoped,
      );
      return { ...reader, pull: pump.pull };
    }),
  };
  const liveSerialization = {
    ...serialization,
    makeUnsafe: () => {
      const parser = serialization.makeUnsafe();
      return {
        ...parser,
        decode: (data: Uint8Array | string) => {
          generation += 1;
          lastInboundMillis = clock.currentTimeMillisUnsafe();
          return parser.decode(data);
        },
      };
    },
  };
  return yield* RpcClient.makeProtocolSocket({
    pingInterval: Duration.infinity,
    pingTimeout: Infinity,
    retryTransientErrors: false,
    retryPolicy: Schedule.recurs(0),
  }).pipe(
    Effect.provideService(Socket.Socket, guardedSocket),
    Effect.provideService(RpcSerialization.RpcSerialization, liveSerialization),
  );
});
