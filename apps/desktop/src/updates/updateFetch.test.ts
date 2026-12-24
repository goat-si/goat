// The updater's network client against a fake Electron net. updateProxy.electron.test.ts runs the real one behind a real proxy.
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { readFileSync } from "node:fs";
import { Readable } from "node:stream";
import { test } from "node:test";
import type { ClientRequest, ClientRequestConstructorOptions, ProxyConfig } from "electron";
import { createUpdateFetch, ROUTE_ANSWER_MS, type UpdateFetchDeps, type UpdateSession } from "./updateFetch.ts";
import { UpdateProxyError, type UpdateProxyEnv } from "./updateProxy.ts";

const URL_ = "https://updates.example.com/latest.json";
const PROXY = "http://user:canary-pw@proxy.corp:8080";

class FakeRequest extends EventEmitter {
  aborted = 0;
  readonly options: ClientRequestConstructorOptions;
  readonly #act: (request: FakeRequest) => void;

  constructor(options: ClientRequestConstructorOptions, act: (request: FakeRequest) => void) {
    super();
    this.options = options;
    this.#act = act;
  }
  end(): void { setImmediate(() => this.#act(this)); }
  abort(): void { this.aborted += 1; }
  answer(statusCode: number, headers: Record<string, string | string[]>, body: Readable): void {
    this.emit("response", Object.assign(body, { statusCode, headers }));
  }
  fail(code: string): void { this.emit("error", new Error(code)); }
}

interface FakeSession extends UpdateSession { readonly partition: string; readonly calls: string[] }

function client(env: UpdateProxyEnv, act: (request: FakeRequest) => void, options: { resolved?: string; readonly pac?: () => Promise<string>; readonly ready?: () => Promise<unknown> } = {}) {
  const requests: FakeRequest[] = [];
  const sessions: FakeSession[] = [];
  const log: string[] = [];
  const deps: UpdateFetchDeps = {
    request: (request) => {
      requests.push(new FakeRequest(request, act));
      return requests.at(-1) as unknown as ClientRequest;
    },
    fromPartition: (partition, { cache }) => {
      let config: ProxyConfig = { mode: "system" };
      const calls: string[] = [`cache ${cache}`];
      const session: FakeSession = {
        partition,
        calls,
        setSpellCheckerEnabled: (enabled) => void calls.push(`spellcheck ${enabled}`),
        setProxy: async (next) => { config = next; calls.push(`proxy ${next.proxyRules ?? next.mode}`); },
        forceReloadProxyConfig: async () => void calls.push("reload"),
        resolveProxy: async () => options.pac !== undefined ? options.pac() : options.resolved ??
          (config.mode === "fixed_servers" ? config.proxyRules!.replace("http://", "PROXY ") : "DIRECT"),
      };
      sessions.push(session);
      return session;
    },
    env: () => env,
    log: (line) => log.push(line),
    ...(options.ready !== undefined ? { ready: options.ready } : {}),
  };
  const fetch = createUpdateFetch(deps);
  const get = (url = URL_, signal: AbortSignal = AbortSignal.timeout(5_000)) =>
    fetch(url, { method: "GET", redirect: "manual", cache: "no-store", headers: { range: "bytes=5-" }, signal });
  return { get, requests, sessions, log };
}
const ok = (request: FakeRequest) => request.answer(200, { etag: '"a"' }, Readable.from([Buffer.from("he"), Buffer.from("llo")], { objectMode: false }));
const caught = async (work: Promise<unknown>): Promise<Error & { code?: string }> => {
  try {
    await work;
  } catch (error) {
    return error as Error;
  }
  throw new Error("expected a rejection");
};

test("sends one hop through a session of its own whose proxy is in place first", async () => {
  const { get, requests, sessions, log } = client({ HTTPS_PROXY: PROXY }, ok);
  const response = await get();
  assert.equal(await response.text(), "hello");
  assert.deepEqual([response.status, response.url, response.headers.get("etag")], [200, URL_, '"a"']);
  await (await get()).text();
  assert.equal(sessions.length, 1, "one session per route");
  assert.deepEqual(sessions[0]!.calls, ["cache false", "spellcheck false", "proxy http://proxy.corp:8080", "reload"]);
  const { method, redirect, cache, headers, session } = requests[0]!.options;
  assert.deepEqual({ method, redirect, cache, headers }, { method: "GET", redirect: "manual", cache: "no-store", headers: { "cache-control": "no-cache", pragma: "no-cache", range: "bytes=5-" } });
  assert.equal(session, sessions[0]);
  assert.deepEqual(log, ["updates: update requests use the proxy from the environment"]);
  assert.doesNotMatch(JSON.stringify([log, sessions, requests.map((request) => request.options)]), /canary/u);
});

test("sends nothing when the proxy is not in place, or the variable names none", async () => {
  for (const [env, resolved] of [[{ HTTPS_PROXY: PROXY }, "DIRECT"], [{ HTTPS_PROXY: "ftp://u:canary-pw@h" }, undefined]] as const) {
    const { get, requests } = client(env, ok, resolved === undefined ? {} : { resolved });
    const error = await caught(get());
    assert.ok(error instanceof UpdateProxyError);
    assert.equal(error.code, "ERR_NO_SUPPORTED_PROXIES");
    assert.doesNotMatch(String(error.stack), /canary/u);
    assert.equal(requests.length, 0);
  }
  // Not for good: the next request sets the proxy up again.
  const options: { resolved?: string } = { resolved: "DIRECT" };
  const { get, sessions } = client({ HTTPS_PROXY: PROXY }, ok, options);
  await caught(get());
  delete options.resolved;
  assert.equal(await (await get()).text(), "hello");
  assert.notEqual(sessions[0]!.partition, sessions[1]!.partition);
});

test("system settings are left alone, and NO_PROXY gets a direct session", async () => {
  const system = client({}, ok);
  await system.get();
  assert.deepEqual(system.sessions[0]!.calls, ["cache false", "spellcheck false"]);
  const direct = client({ HTTPS_PROXY: PROXY, NO_PROXY: "example.com" }, ok);
  await direct.get();
  assert.deepEqual(direct.sessions[0]!.calls, ["cache false", "spellcheck false", "proxy direct", "reload"]);
});

test("the credentials go to their own proxy, once, and never to a server", async () => {
  const answers: unknown[][] = [];
  const ask = (request: FakeRequest, asker: object) =>
    request.emit("login", { scheme: "basic", realm: "r", ...asker }, (...given: unknown[]) => answers.push(given));
  const { get } = client({ HTTPS_PROXY: PROXY }, (request) => {
    ask(request, { isProxy: false, host: "updates.example.com", port: 443 });
    ask(request, { isProxy: false, host: "proxy.corp", port: 8080 });
    ask(request, { isProxy: true, host: "other.corp", port: 8080 });
    ask(request, { isProxy: true, host: "proxy.corp", port: 8081 });
    ask(request, { isProxy: true, host: "proxy.corp", port: 8080 });
    ask(request, { isProxy: true, host: "proxy.corp", port: 8080 });
    request.answer(407, {}, Readable.from([]));
  });
  const error = await caught(get());
  assert.ok(error instanceof UpdateProxyError);
  assert.equal(error.code, "ERR_PROXY_AUTH_REQUESTED");
  assert.deepEqual(answers, [[], [], [], [], ["user", "canary-pw"], []]);
});

test("answers a redirect with the server's own Location and does not follow it", async () => {
  for (const location of ["../next", "http://updates.example.com/x", "file:///etc/passwd", "https://u:p@updates.example.com/"]) {
    const { get, requests } = client({}, (request) => {
      request.emit("redirect", 302, "GET", "https://resolved.example.com/", { location: [location] });
      request.fail("Redirect was cancelled");
    });
    const response = await get();
    assert.deepEqual([response.status, response.headers.get("location"), response.body], [302, location, null]);
    assert.equal(requests.length, 1);
  }
});

test("blames the proxy only for what a proxy causes", async () => {
  const failing = (env: UpdateProxyEnv, code: string, resolved?: string) =>
    caught(client(env, (request) => request.fail(`net::${code}`), resolved === undefined ? {} : { resolved }).get());
  for (const [env, code, resolved] of [
    [{ HTTPS_PROXY: PROXY }, "ERR_TUNNEL_CONNECTION_FAILED"],
    [{ HTTPS_PROXY: PROXY }, "ERR_EMPTY_RESPONSE"],
    [{ HTTPS_PROXY: PROXY }, "ERR_CONNECTION_RESET"],
    [{}, "ERR_PROXY_CONNECTION_FAILED"],
    [{}, "ERR_MANDATORY_PROXY_CONFIGURATION_FAILED"],
    [{}, "ERR_CONNECTION_TIMED_OUT", "PROXY system.corp:3128; DIRECT"],
  ] as const) {
    const error = await failing(env, code, resolved);
    assert.ok(error instanceof UpdateProxyError, code);
    assert.equal(error.code, code);
  }
  for (const [env, code] of [
    [{}, "ERR_NAME_NOT_RESOLVED"],
    [{ HTTPS_PROXY: PROXY, NO_PROXY: "*" }, "ERR_CONNECTION_REFUSED"],
    [{ HTTPS_PROXY: PROXY }, "ERR_INTERNET_DISCONNECTED"],
    [{ HTTPS_PROXY: PROXY }, "ERR_INVALID_REDIRECT"],
    [{ HTTPS_PROXY: PROXY }, "ERR_CERT_AUTHORITY_INVALID"],
  ] as const) {
    const error = await failing(env, code);
    assert.ok(!(error instanceof UpdateProxyError), code);
    assert.deepEqual([error.message, error.code], [`net::${code}`, code]);
  }
});

test("the timeout ends a request that gets no answer, and the login shell cannot hold one past it", async () => {
  const silent = client({ HTTPS_PROXY: PROXY }, () => undefined);
  const error = await caught(silent.get(URL_, AbortSignal.timeout(20)));
  assert.ok(error instanceof UpdateProxyError);
  assert.equal(error.code, "ERR_TIMED_OUT");
  assert.equal(silent.requests[0]!.aborted, 1);
  assert.equal((await caught(client({}, () => undefined).get(URL_, AbortSignal.timeout(20)))).name, "TimeoutError");
  const waiting = client({}, ok, { ready: () => new Promise(() => undefined) });
  assert.equal((await caught(waiting.get(URL_, AbortSignal.timeout(20)))).name, "TimeoutError");
  assert.equal(waiting.requests.length, 0);
});

test("a PAC file that never arrives is a proxy problem, and holds a timed-out request for ROUTE_ANSWER_MS only", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const sent = Promise.withResolvers<void>();
  const asked = Promise.withResolvers<void>();
  const deadline = new AbortController();
  const { get } = client({}, () => sent.resolve(), {
    pac: () => {
      asked.resolve();
      return new Promise(() => undefined);
    },
  });
  let settled = false;
  const failure = caught(get(URL_, deadline.signal)).finally(() => { settled = true; });
  await sent.promise;
  deadline.abort(new DOMException("timed out", "TimeoutError"));
  await asked.promise;
  t.mock.timers.tick(ROUTE_ANSWER_MS - 1);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(settled, false);
  t.mock.timers.tick(1);
  const error = await failure;
  assert.ok(error instanceof UpdateProxyError);
  assert.equal(error.code, "ERR_TIMED_OUT");
});

test("a response header beyond Latin-1 reads as Node's fetch reads it", async () => {
  const { get } = client({}, (request) => request.answer(200, { "x-note": "업데이트", "x-latin": "café" }, Readable.from([])));
  const { headers } = await get();
  assert.equal(Buffer.from(headers.get("x-note") ?? "", "latin1").toString("utf8"), "업데이트");
  assert.equal(headers.get("x-latin"), "café");
});

test("the environment is read after the login shell answered", async () => {
  const env: Record<string, string> = {};
  const { get, sessions } = client(env, ok, { ready: async () => { env.https_proxy = PROXY; } });
  await get();
  assert.ok(sessions[0]!.calls.includes("proxy http://proxy.corp:8080"));
});

test("a timeout, a failure or a cancel in the middle of the body ends the request", async () => {
  const start = (request: FakeRequest) => {
    const body = new Readable({ read: () => undefined });
    body.push(Buffer.from("part"));
    request.answer(200, {}, body);
  };
  const timedOut = client({ HTTPS_PROXY: PROXY }, start);
  const late = await timedOut.get(URL_, AbortSignal.timeout(50));
  assert.equal((await caught(late.text())).name, "TimeoutError");
  assert.equal(timedOut.requests[0]!.aborted, 1);

  const cancelled = client({ HTTPS_PROXY: PROXY }, start);
  await (await cancelled.get()).body!.cancel();
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(cancelled.requests[0]!.aborted, 1);

  let fail = (): void => undefined;
  const broken = client({ HTTPS_PROXY: PROXY }, (request) => {
    const body = new Readable({ read: () => undefined });
    fail = () => void body.destroy(new Error("net::ERR_CONNECTION_RESET"));
    request.answer(200, {}, body);
  });
  const response = await broken.get();
  fail();
  assert.match((await caught(response.text())).message, /ERR_CONNECTION_RESET/u);
});

test("the app gives the updater this client, with the environment the login shell fills", () => {
  const install = readFileSync(new URL("../mainSubsystemInstall.ts", import.meta.url), "utf8");
  const wiring = /fetch: createUpdateFetch\(\{([\s\S]*?)\n    \}\)/u.exec(install)?.[1] ?? "";
  assert.match(wiring, /env: \(\) => hostEnv,/u);
  assert.match(wiring, /ready: \(\) => shellEnvironment\.firstAnswer\(\),/u);
});
