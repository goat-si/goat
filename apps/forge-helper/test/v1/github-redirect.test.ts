import assert from "node:assert/strict";
import { createServer } from "node:http";
import { mkdir, unlink } from "node:fs/promises";
import { homedir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Scope from "effect/Scope";
import * as Exit from "effect/Exit";
import { HttpClient, HttpClientRequest } from "effect/http";
import { SourceControlHost, type SourceControlProcessInput } from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";
import { VcsProcessSpawnError } from "../../../../packages/v1/contracts/src/vcs.ts";
import * as GitHubHttpClient from "../../../../packages/v1/source-control-github/src/server/GitHubHttpClient.ts";
import { makeHttpClient } from "../../src/host/http.ts";
import { noReplayGitHubHttpLayer } from "../../src/drivers/github-http.ts";
import { HostRequestContext } from "../../src/host/settings.ts";
import { makeHost } from "../../src/host/index.ts";
import { processSucceeded, settingsWith } from "../support/fakes.ts";

const scratch = path.join(homedir(), ".cache/goat2/scratch/forge");

test("socket mutation transport never replays a redirected write", async () => {
  await mkdir(scratch, { recursive: true });
  const socket = path.join(scratch, `github-write-redirect-${process.pid}.sock`);
  let calls = 0;
  const server = createServer((req, res) => {
    calls++;
    if (req.url === "/safe") res.writeHead(302, { location: "/ok" });
    else if (req.url !== "/ok") res.writeHead(307, { location: "/redirect-target" });
    res.end("ok");
  });
  await new Promise<void>((resolve, reject) => { server.once("error", reject); server.listen(socket, resolve); });
  const host = SourceControlHost.of({ ...makeHost({ get: () => settingsWith() }), process: { run: () => processSucceeded(socket) } });
  const scope = Scope.makeUnsafe();
  try {
    const built = Scope.provide(scope)(Layer.build(noReplayGitHubHttpLayer.pipe(Layer.provide(Layer.mergeAll(
      Layer.succeed(SourceControlHost, host), Layer.succeed(HttpClient.HttpClient, makeHttpClient()),
    )))));
    const client = Context.get(await Effect.runPromise(built), HttpClient.HttpClient);
    const read = await Effect.runPromise(client.execute(HttpClientRequest.get("https://api.github.com/safe")));
    assert.equal(await Effect.runPromise(read.text), "ok");
    assert.equal(calls, 2);
    calls = 0;
    const request = HttpClientRequest.post("https://api.github.com/start").pipe(HttpClientRequest.bodyText("payload"));
    const result = await Effect.runPromise(Effect.result(client.execute(request).pipe(Effect.provideService(HostRequestContext, { noWriteReplay: true }))));
    assert.equal(result._tag, "Failure");
    assert.equal(calls, 1);
  } finally {
    await Effect.runPromise(Scope.close(scope, Exit.void));
    await new Promise<void>((resolve, reject) => server.close((err) => err ? reject(err) : resolve()));
    await unlink(socket).catch(() => {});
  }
});

test("socket transport rejects cross-origin redirects and preserves safe same-origin hops", async () => {
  await mkdir(scratch, { recursive: true });
  const socket = path.join(scratch, `github-redirect-${process.pid}.sock`);
  const requests: Array<{url: string; host: string | undefined; method: string}> = [];
  const server = createServer((req, res) => {
    requests.push({ url: req.url!, host: req.headers.host, method: req.method! });
    if (req.url === "/same") { res.writeHead(302, { location: "/ok" }); res.end(); }
    else if (req.url!.startsWith("/cross")) { res.writeHead(Number(req.url!.slice(6)), { location: "https://other.test/target" }); res.end(); }
    else if (req.url!.startsWith("/post")) { res.writeHead(Number(req.url!.slice(5)), { location: "/ok" }); res.end(); }
    else { res.end("ok"); }
  });
  await new Promise<void>((resolve, reject) => { server.once("error", reject); server.listen(socket, resolve); });
  const host = SourceControlHost.of({ ...makeHost({ get: () => settingsWith() }), process: { run: (input: SourceControlProcessInput) => {
    assert.equal(input.command, "gh"); assert.deepEqual(input.args, ["config", "get", "http_unix_socket"]);
    return processSucceeded(socket);
  } } });
  const scope = Scope.makeUnsafe();
  try {
    const built = Scope.provide(scope)(Layer.build(GitHubHttpClient.layer.pipe(Layer.provide(Layer.mergeAll(
      Layer.succeed(SourceControlHost, host), Layer.succeed(HttpClient.HttpClient, makeHttpClient()),
    )))));
    const client = Context.get(await Effect.runPromise(built), HttpClient.HttpClient);
    const same = await Effect.runPromise(client.execute(HttpClientRequest.get("https://api.github.com/same")));
    assert.equal(await Effect.runPromise(same.text), "ok");
    assert.deepEqual(requests.slice(0, 2).map((r) => [r.url, r.host]), [["/same", "api.github.com"], ["/ok", "api.github.com"]]);
    for (const status of [301, 302, 303, 307, 308]) {
      const result = await Effect.runPromise(Effect.result(client.execute(HttpClientRequest.get(`https://api.github.com/cross${status}`).pipe(HttpClientRequest.bearerToken("synthetic-canary")))));
      assert.equal(result._tag, "Failure", `cross-origin ${status} must be refused`);
    }
    assert.equal(requests.filter((r) => r.host === "other.test").length, 0);
    const rewrite = await Effect.runPromise(Effect.result(client.execute(HttpClientRequest.post("https://api.github.com/post303").pipe(HttpClientRequest.bodyText("payload")))));
    assert.equal(rewrite._tag, "Failure");
    for (const status of [307, 308]) {
      const redirected = await Effect.runPromise(client.execute(HttpClientRequest.post(`https://api.github.com/post${status}`).pipe(HttpClientRequest.bodyText("payload"))));
      assert.equal(await Effect.runPromise(redirected.text), "ok");
      assert.equal(requests.at(-1)?.method, "POST");
    }
  } finally {
    await Effect.runPromise(Scope.close(scope, Exit.void));
    await new Promise<void>((resolve, reject) => server.close((err) => err ? reject(err) : resolve()));
    await unlink(socket).catch(() => {});
  }
});

test("ordinary GitHub HTTP client refuses cross-origin redirects before destination dispatch", async () => {
  let destinationCalls = 0;
  const target = createServer((_req, res) => { destinationCalls++; res.end("unexpected"); });
  await new Promise<void>((resolve) => target.listen(0, "127.0.0.1", resolve));
  const targetPort = (target.address() as { port: number }).port;
  const source = createServer((req, res) => {
    if (req.url === "/same") { res.writeHead(302, { location: "/ok" }); res.end(); return; }
    if (req.url === "/ok") { res.end("ok"); return; }
    res.writeHead(Number(req.url!.slice(1)), { location: `http://127.0.0.1:${targetPort}/target` }); res.end();
  });
  await new Promise<void>((resolve) => source.listen(0, "127.0.0.1", resolve));
  const sourcePort = (source.address() as { port: number }).port;
  const origin = `http://127.0.0.1:${sourcePort}`;
  const host = SourceControlHost.of({ ...makeHost({ get: () => settingsWith() }), process: { run: (input: SourceControlProcessInput) => Effect.fail(new VcsProcessSpawnError({ operation: input.operation, command: input.command, cwd: input.cwd, cause: new Error("gh unavailable") })) } });
  const scope = Scope.makeUnsafe();
  try {
    const context = await Effect.runPromise(Scope.provide(scope)(Layer.build(GitHubHttpClient.layer.pipe(Layer.provide(Layer.mergeAll(
      Layer.succeed(SourceControlHost, host), Layer.succeed(HttpClient.HttpClient, makeHttpClient()),
    ))))));
    const client = Context.get(context, HttpClient.HttpClient);
    const same = await Effect.runPromise(client.execute(HttpClientRequest.get(`${origin}/same`)));
    assert.equal(await Effect.runPromise(same.text), "ok");
    for (const status of [301, 302, 303, 307, 308]) {
      const result = await Effect.runPromise(Effect.result(client.execute(HttpClientRequest.get(`${origin}/${status}`).pipe(HttpClientRequest.bearerToken("synthetic-ordinary")))));
      assert.equal(result._tag, "Failure");
    }
    assert.equal(destinationCalls, 0);
  } finally {
    await Effect.runPromise(Scope.close(scope, Exit.void));
    await new Promise<void>((resolve, reject) => source.close((err) => err ? reject(err) : resolve()));
    await new Promise<void>((resolve, reject) => target.close((err) => err ? reject(err) : resolve()));
  }
});
