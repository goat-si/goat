import { test } from "node:test";
import assert from "node:assert/strict";
import * as Effect from "effect/Effect";
import { HttpClient, HttpClientResponse } from "effect/http";
import * as Schema from "effect/Schema";
import { SourceControlHost } from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";
import { makeHost, HostRequestContext } from "../../src/host/index.ts";
import * as OriginCli from "../../../../packages/v1/source-control-cursor-origin/src/server/OriginCli.ts";
import { processSucceeded, settingsWith } from "../support/fakes.ts";
import type { SourceControlProcessInput } from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";

test("Origin API sends its admitted credential without reading the ambient CLI token", async () => {
  const commands: string[] = []; const sent: string[] = [];
  const base = makeHost({ get: () => settingsWith() });
  const host = SourceControlHost.of({ ...base, process: { run: (input: SourceControlProcessInput) => { commands.push(input.args.join(" ")); return processSucceeded("synthetic-ambient"); } } });
  const http = HttpClient.make((request) => {
    sent.push(request.headers.authorization ?? "");
    return Effect.succeed(HttpClientResponse.fromWeb(request, new Response("{}", { status: 200 })));
  });
  const program = Effect.gen(function* () {
    const cli = yield* OriginCli.OriginCli;
    return yield* cli.api({ cwd: process.cwd(), operation: "test", path: "/v1/origin/test" }, Schema.Unknown);
  }).pipe(
    Effect.provide(OriginCli.layer),
    Effect.provideService(SourceControlHost, host),
    Effect.provideService(HttpClient.HttpClient, http),
    Effect.provideService(HostRequestContext, { credential: { provider: "cursor-origin", origin: "https://origin.cursor.com", value: "synthetic-admitted" } }),
    Effect.scoped,
  );
  await Effect.runPromise(program);
  assert.deepEqual(sent, ["Bearer synthetic-admitted"]);
  assert.deepEqual(commands, []);
  const withoutSnapshot = Effect.gen(function* () {
    const cli = yield* OriginCli.OriginCli;
    return yield* cli.api({ cwd: process.cwd(), operation: "test", path: "/v1/origin/test" }, Schema.Unknown);
  }).pipe(
    Effect.provide(OriginCli.layer),
    Effect.provideService(SourceControlHost, host),
    Effect.provideService(HttpClient.HttpClient, http),
    Effect.provideService(HostRequestContext, {}),
    Effect.scoped,
    Effect.result,
  );
  assert.equal((await Effect.runPromise(withoutSnapshot))._tag, "Failure");
  assert.deepEqual(sent, ["Bearer synthetic-admitted"]);
  assert.deepEqual(commands, []);
});
