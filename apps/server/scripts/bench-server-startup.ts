// @effect-diagnostics nodeBuiltinImport:off globalFetch:off globalTimers:off globalDate:off globalConsole:off preferSchemaOverJson:off -- isolated benchmark process measures native JSON encoding.
import * as NodeFS from "node:fs";
import * as NodeFSP from "node:fs/promises";
import * as NodePath from "node:path";
import * as NodeReadline from "node:readline";
import * as NodeUtil from "node:util";
import * as NodePerfHooks from "node:perf_hooks";
import { CommandId, WsRpcGroup, type OrchestrationV2ShellSnapshot } from "@goat/contracts";
import { GOAT_ENVIRONMENT_PATH } from "@goat/contracts/legacyT3Names";
import * as Effect from "effect/Effect";
import * as Deferred from "effect/Deferred";
import * as DateTime from "effect/DateTime";
import * as Stream from "effect/Stream";
import * as RpcClient from "effect/rpc/RpcClient";
import { makeFixture } from "./bench/serverFixture.ts";
import { makeProtocol } from "./bench/serverLoad.ts";
import { makeMcpLoad } from "./bench/mcpLoad.ts";
import { distribution, shortTable } from "./bench/report.ts";

const { values } = NodeUtil.parseArgs({
  options: {
    db: { type: "string" },
    clients: { type: "string", default: "6" },
    "duration-s": { type: "string", default: "120" },
    "output-dir": { type: "string", default: ".goat/bench/startup" },
    help: { type: "boolean", default: false },
  },
});
if (values.help) {
  console.log(
    "Usage: node apps/server/scripts/bench-server-startup.ts --db <statev2.sqlite> [--clients 6] [--duration-s 120] [--output-dir path]",
  );
  process.exit(0);
}
const clients = Number(values.clients),
  duration = Number(values["duration-s"]);
if (
  !values.db ||
  !Number.isInteger(clients) ||
  clients < 1 ||
  clients > 100 ||
  !Number.isFinite(duration) ||
  duration <= 0
)
  throw new Error(
    "--db is required; --clients must be an integer 1..100 and --duration-s positive",
  );
const output = NodePath.resolve(values["output-dir"]);
await NodeFSP.mkdir(output, { recursive: true });
const fixture = await makeFixture(1, NodePath.resolve(values.db));
const report: Record<string, unknown> = {
  status: "incomplete",
  clients,
  durationSeconds: duration,
  workload:
    "First half: config and projection reads. Second half: reads plus one thread metadata change per cycle, with all clients subscribed to shell updates.",
  mcp: "Read-only MCP client authorized through the fixture's browser session; thread.list every two seconds.",
  slowSqlCoverage: "Native operations >=50 ms; ring holds at most 64 entries for 60 seconds.",
};
const started = fixture.spawnTime;
const samples: Array<{ kind: string; atMs: number; ms: number; error?: string }> = [];
const firstShell: Array<number | null> = Array.from({ length: clients }, () => null);
let failure: unknown;
const slowSql = new Map<string, unknown>();
const collectionErrors: string[] = [];
let pendingCollection: Promise<void> | undefined;
const collect = async () => {
  if (pendingCollection) return;
  pendingCollection = (async () => {
    try {
      const value = (await fixture.receipt("snapshot", "snapshot")) as {
        slowSql: { value: Array<{ completedAtMs: number; owner: string; operation: string }> };
      };
      for (const row of value.slowSql.value) slowSql.set(JSON.stringify(row), row);
    } finally {
      pendingCollection = undefined;
    }
  })();
  await pendingCollection;
};
const collector = setInterval(() => {
  void collect().catch((error: unknown) => {
    collectionErrors.push(String(error).replaceAll(fixture.credential, "[credential]"));
  });
}, 1000);
const ready = fixture.ready.then(() => NodePerfHooks.performance.now() - started);
async function listening() {
  while (fixture.child.exitCode === null && NodePerfHooks.performance.now() - started < 180_000) {
    try {
      const response = await fetch(fixture.origin + GOAT_ENVIRONMENT_PATH, {
        signal: AbortSignal.timeout(1000),
      });
      if (response.ok) return NodePerfHooks.performance.now() - started;
    } catch {
      /* server is not listening yet */
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error("Descriptor did not answer");
}
const listener = listening();
try {
  report.httpListeningMs = await listener;
  report.readyMs = await ready;
  const workloadStart = NodePerfHooks.performance.now();
  const deadline = workloadStart + duration * 1000;
  await Promise.all([
    (async () => {
      try {
        const list = await makeMcpLoad(fixture.origin, fixture.credential);
        let count = 0;
        while (NodePerfHooks.performance.now() < deadline) {
          const begin = NodePerfHooks.performance.now();
          await list();
          count++;
          samples.push({
            kind: "mcp-thread-list",
            atMs: begin - workloadStart,
            ms: NodePerfHooks.performance.now() - begin,
          });
          const wait = Math.min(
            deadline - NodePerfHooks.performance.now(),
            2000 - (NodePerfHooks.performance.now() - begin),
          );
          if (wait > 0) await new Promise((resolve) => setTimeout(resolve, wait));
        }
        if (count === 0) throw new Error("Benchmark MCP workload did not run");
      } catch (error) {
        samples.push({
          kind: "mcp-thread-list",
          atMs: NodePerfHooks.performance.now() - workloadStart,
          ms: 0,
          error: String(error).replaceAll(fixture.credential, "[credential]"),
        });
      }
    })(),
    ...Array.from({ length: clients }, async (_, index) => {
      const connect = NodePerfHooks.performance.now();
      try {
        const protocol = await makeProtocol(fixture.origin, fixture.credential);
        await Effect.runPromise(
          Effect.scoped(
            Effect.gen(function* () {
              const client = yield* RpcClient.make(WsRpcGroup);
              const snapshot = yield* Deferred.make<OrchestrationV2ShellSnapshot>();
              yield* Effect.forkScoped(
                client["orchestration.subscribeShell"]({}).pipe(
                  Stream.runForEach((item) =>
                    item.kind === "snapshot"
                      ? Deferred.succeed(snapshot, item.snapshot).pipe(Effect.asVoid)
                      : Effect.void,
                  ),
                ),
              );
              const shell = yield* Deferred.await(snapshot).pipe(Effect.timeout("90 seconds"));
              firstShell[index] = NodePerfHooks.performance.now() - connect;
              const encodeStart = NodePerfHooks.performance.now();
              const shellBytes = Buffer.byteLength(JSON.stringify(shell));
              samples.push({
                kind: "client-shell-json",
                atMs: 0,
                ms: NodePerfHooks.performance.now() - encodeStart,
              });
              report.shellBytes = shellBytes;
              const threadId = shell.threads.reduce<(typeof shell.threads)[number] | undefined>(
                (recent, thread) =>
                  recent === undefined ||
                  DateTime.toEpochMillis(thread.updatedAt) >
                    DateTime.toEpochMillis(recent.updatedAt)
                    ? thread
                    : recent,
                undefined,
              )?.id;
              if (!threadId)
                return yield* Effect.die(new Error("Shell snapshot has no active threads"));
              let change = 0;
              while (NodePerfHooks.performance.now() < deadline) {
                const cycle = NodePerfHooks.performance.now();
                const outcome = <A, E>(action: Effect.Effect<A, E>) =>
                  action.pipe(
                    Effect.timeout("30 seconds"),
                    Effect.exit,
                    Effect.map((result) =>
                      result._tag === "Failure" ? String(result.cause) : undefined,
                    ),
                  );
                const actions: Array<readonly [string, Effect.Effect<string | undefined>]> = [
                  ["config", outcome(client["server.getConfig"]({}))],
                  [
                    "projection",
                    outcome(client["orchestration.getThreadProjection"]({ threadId })),
                  ],
                ];
                if (index === 0 && cycle - workloadStart >= (duration * 1000) / 2) {
                  change++;
                  actions.push([
                    "change",
                    outcome(
                      client["orchestration.dispatchCommand"]({
                        type: "thread.metadata.update",
                        commandId: CommandId.make(`benchmark-runtime-${change}`),
                        threadId,
                        title: `Benchmark runtime ${change}`,
                      }),
                    ),
                  ]);
                }
                for (const [kind, action] of actions) {
                  const atMs = NodePerfHooks.performance.now() - workloadStart;
                  const begin = NodePerfHooks.performance.now();
                  const result = yield* action;
                  samples.push({
                    kind,
                    atMs,
                    ms: NodePerfHooks.performance.now() - begin,
                    ...(result === undefined ? {} : { error: result }),
                  });
                  if (kind === "config" && result === undefined && report.firstRpcMs === undefined)
                    report.firstRpcMs = NodePerfHooks.performance.now() - started;
                }
                const wait = Math.min(
                  deadline - NodePerfHooks.performance.now(),
                  500 - (NodePerfHooks.performance.now() - cycle),
                );
                if (wait > 0) yield* Effect.sleep(wait);
              }
            }).pipe(Effect.provide(protocol)),
          ),
        );
      } catch (error) {
        samples.push({
          kind: `client-${index + 1}`,
          atMs: NodePerfHooks.performance.now() - workloadStart,
          ms: NodePerfHooks.performance.now() - connect,
          error: String(error).replaceAll(fixture.credential, "[credential]"),
        });
      }
    }),
  ]);
  report.firstShellMs = firstShell;
  report.samples = samples;
  const windows: Record<string, Record<string, unknown>> = {};
  for (const kind of ["config", "projection", "change", "mcp-thread-list"]) {
    for (let i = 0; i < Math.ceil(duration / 10); i++) {
      const rows = samples.filter(
        (s) => s.kind === kind && s.atMs >= i * 10_000 && s.atMs < (i + 1) * 10_000,
      );
      (windows[`${i * 10}-${(i + 1) * 10}s`] ??= {})[kind] = {
        latency: distribution(rows.filter((s) => !s.error).map((s) => s.ms)),
        failures: rows.filter((s) => s.error).length,
      };
    }
  }
  report.windows = windows;
  clearInterval(collector);
  await pendingCollection;
  report.snapshot = await fixture.receipt("snapshot", "snapshot");
  report.slowSql = [...slowSql.values()];
  report.collectionErrors = collectionErrors;
  report.status =
    samples.some((s) => s.error) || firstShell.some((v) => v === null) ? "incomplete" : "completed";
  console.log(
    `Listening ${report.httpListeningMs} ms; ready ${report.readyMs} ms; first RPC ${report.firstRpcMs} ms; shell ${JSON.stringify(firstShell)}`,
  );
  console.log(
    shortTable(
      ["config", "projection", "change", "mcp-thread-list", "client-shell-json"].map(
        (kind) =>
          [
            kind,
            distribution(samples.filter((s) => s.kind === kind && !s.error).map((s) => s.ms)),
          ] as const,
      ),
    ),
  );
} catch (error) {
  failure = error;
  report.error = String(error).replaceAll(fixture.credential, "[credential]");
} finally {
  clearInterval(collector);
  try {
    await fixture.close();
  } catch (error) {
    failure ??= error;
    report.shutdownError = String(error);
  }
  try {
    const spans = new Map<string, { count: number; maxMs: number }>();
    for (const file of (await NodeFSP.readdir(fixture.root)).filter((name) =>
      name.startsWith("trace.ndjson"),
    )) {
      await NodeFSP.copyFile(NodePath.join(fixture.root, file), NodePath.join(output, file));
      for await (const line of NodeReadline.createInterface({
        input: NodeFS.createReadStream(NodePath.join(fixture.root, file)),
        crlfDelay: Infinity,
      })) {
        if (!line.trim()) continue;
        const row = JSON.parse(line);
        if (
          typeof row.name !== "string" ||
          typeof row.durationMs !== "number" ||
          typeof row.startTimeUnixNano !== "string"
        )
          continue;
        const at = Number(BigInt(row.startTimeUnixNano) / 1_000_000n) - fixture.spawnWallTime;
        if (at < 0 || at > 120_000) continue;
        const current = spans.get(row.name) ?? { count: 0, maxMs: 0 };
        current.count++;
        current.maxMs = Math.max(current.maxMs, row.durationMs);
        spans.set(row.name, current);
      }
    }
    report.providerTurnStartSpans = spans.get("ProviderTurnStartService.start") ?? null;
    report.providerTurnCoverage =
      "Observed retained trace spans only; absence is not proof that no provider turn started.";
    report.startupSpans = [...spans]
      .map(([name, stats]) => ({ name, ...stats }))
      .sort((a, b) => b.maxMs - a.maxMs);
  } catch (error) {
    report.traceError = String(error);
    failure ??= error;
  }
  await NodeFSP.writeFile(
    NodePath.join(output, "summary.json"),
    JSON.stringify(report, null, 2) + "\n",
  );
  await fixture.remove();
}
if (failure || report.status !== "completed") {
  console.error(report.error ?? "Benchmark incomplete");
  process.exitCode = 1;
}
