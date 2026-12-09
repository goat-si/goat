import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer, type Server } from "node:http";
import * as Effect from "effect/Effect";
import { FetchHttpClient, HttpClientRequest } from "effect/http";
import { makeHttpClient } from "../../src/host/http.ts";
import { HostRequestContext } from "../../src/host/settings.ts";
import { portOf } from "../support/fakes.ts";

const listen = (server: Server) => new Promise<string>((resolve) => server.listen(0, "127.0.0.1", () => resolve(`http://127.0.0.1:${portOf(server)}`)));
const close = (server: Server) => new Promise<void>((resolve, reject) => { server.close((err) => err ? reject(err) : resolve()); server.closeAllConnections(); });

test("the common transport refuses cross-origin redirects for each provider scenario", async () => {
  let targetRequests = 0, initialRequests = 0;
  const received: string[] = [];
  const target = createServer((_req, res) => { targetRequests++; res.end("unexpected"); });
  const targetUrl = await listen(target);
  const source = createServer((req, res) => { initialRequests++; received.push(String(req.headers.authorization)); res.writeHead(Number(req.url!.split("/").at(-1)), { location: `${targetUrl}/sink` }); res.end(); });
  const sourceUrl = await listen(source);
  try {
    const http = makeHttpClient();
    for (const provider of ["github", "cursor-origin", "bitbucket", "azure", "forgejo", "gitcafe"]) {
      for (const status of [301, 302, 303, 307, 308]) {
        const request = HttpClientRequest.get(`${sourceUrl}/${provider}/${status}`).pipe(HttpClientRequest.bearerToken("synthetic-http-canary"));
        const effect = http.execute(request).pipe(
          Effect.provideService(FetchHttpClient.RequestInit, { redirect: "follow" }),
          Effect.provideService(FetchHttpClient.Fetch, () => { throw new Error("ambient fetch must not run"); }),
        );
        const result = await Effect.runPromise(Effect.result(effect));
        assert.equal(result._tag, "Failure");
        assert.ok(!JSON.stringify(result.failure).includes("synthetic-http-canary"));
      }
    }
    assert.equal(initialRequests, 30); assert.equal(targetRequests, 0);
    assert.ok(received.every((value) => value === "Bearer synthetic-http-canary"));
  } finally { await close(source); await close(target); }
});

test("same-origin GET redirects and replayable 307/308 bodies work; unsafe rewrites are refused", async () => {
  const received: Array<{ method: string; body: string; authorization: string | undefined }> = [];
  const source = createServer((req, res) => {
    if (req.url!.startsWith("/redirect/")) { res.writeHead(Number(req.url!.slice(10).split("?")[0]), { location: "/end?new=1" }); res.end(); return; }
    let body = ""; req.on("data", (chunk) => { body += chunk; }); req.on("end", () => { received.push({ method: req.method!, body, authorization: req.headers.authorization }); res.end("ok"); });
  });
  const origin = await listen(source);
  try {
    const http = makeHttpClient();
    for (const status of [301, 302, 303, 307, 308]) {
      const response = await Effect.runPromise(http.execute(HttpClientRequest.get(`${origin}/redirect/${status}?old=1`).pipe(HttpClientRequest.bearerToken("synthetic"))));
      assert.equal(await Effect.runPromise(response.text), "ok");
    }
    for (const status of [307, 308]) {
      const request = HttpClientRequest.post(`${origin}/redirect/${status}`).pipe(HttpClientRequest.bearerToken("synthetic"), HttpClientRequest.bodyText("payload"));
      const response = await Effect.runPromise(http.execute(request)); assert.equal(await Effect.runPromise(response.text), "ok");
    }
    const refused = await Effect.runPromise(Effect.result(http.execute(HttpClientRequest.post(`${origin}/redirect/302`).pipe(HttpClientRequest.bodyText("payload")))));
    assert.equal(refused._tag, "Failure");
    assert.equal(received.length, 7);
    assert.deepEqual(received.slice(-2).map((r) => [r.method, r.body, r.authorization]), [["POST", "payload", "Bearer synthetic"], ["POST", "payload", "Bearer synthetic"]]);
  } finally { await close(source); }
});

test("a mutation-scoped request never replays on a same-origin redirect", async () => {
  let calls = 0;
  const server = createServer((req, res) => { calls++; if (req.url === "/start") res.writeHead(307, { location: "/end" }); res.end("ok"); });
  const origin = await listen(server);
  try {
    const request = HttpClientRequest.post(`${origin}/start`).pipe(HttpClientRequest.bodyText("payload"));
    const result = await Effect.runPromise(Effect.result(makeHttpClient().execute(request).pipe(Effect.provideService(HostRequestContext, { noWriteReplay: true }))));
    assert.equal(result._tag, "Failure");
    assert.equal(calls, 1);
  } finally { await close(server); }
});
