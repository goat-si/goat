// GitHub contract recorder (Forge-to-Rust Track B, GitHub lane).
//
// Runs the real forge helper (server.ts -> registry.ts -> drivers/github.ts -> v1
// source-control-github) in-process against scripted GitHub answers, and writes each scenario as a
// replay fixture for crates/goat2-host-forge/src/forge/native/replay.rs: the helper RPC, the answer
// the host would get from HelperBackend, and every upstream HTTP exchange in the order the helper
// sent them. The native Rust provider must send the same requests and give the same answer.
//
// Usage (from apps/forge-helper):
//   node --import ../../packages/v1/shared/src/testing/gitEnv.setup.ts --import ./test/support/v1Hooks.ts \
//     --import ./test/github-contract/client-hook.ts test/github-contract/record.ts [--check] scenarios/<file>.ts...
// --check re-records and fails when a committed fixture differs (drift between helper and fixtures).
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeFileSystem from "@effect/platform-node/NodeFileSystem";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as ManagedRuntime from "effect/ManagedRuntime";
import * as Scope from "effect/Scope";
import { HttpClient, HttpClientResponse } from "effect/http";
import { SourceControlHost } from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";
import type { SourceControlProcessInput } from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";
import * as SourceControlRateLimit from "../../../../packages/v1/source-control-core/src/server/SourceControlRateLimit.ts";
import { HostRequestContext, makeHost } from "../../src/host/index.ts";
import type { ProviderRuntime } from "../../src/drivers/runtime.ts";
import { createV1Driver, parseV1Settings } from "../../src/drivers/registry.ts";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { createServer } from "../../src/server.ts";
import { processSucceeded, settingsWith } from "../support/fakes.ts";
import type { Incoming, Reply, Scenario } from "./scenario.ts";

export const TOKEN = "recorder-token-CANARY";
/** The clock every recording runs at, unless a scenario sets `now`. */
export const FIXED_NOW = "2026-12-11T00:00:00.000Z";
const FIXTURES = path.resolve(import.meta.dirname, "../../../../crates/goat2-host-forge/tests/fixtures/forge-contract/github");
/** Request headers a fixture pins; anything else (user-agent, content-length) is transport detail. */
const PINNED = ["authorization", "accept", "x-github-api-version", "if-none-match", "content-type"];

interface Recorded { incoming: Incoming; reply: Exclude<Reply, "close"> | "close" }

function apiBase(host: string): string {
  const h = host.toLowerCase();
  if (h === "github.com") return "https://api.github.com";
  if (h.endsWith(".ghe.com")) return `https://api.${h}`;
  return `https://${h}`;
}

function harness(scenario: Scenario, recorded: Recorded[], processes: string[][]) {
  const client = HttpClient.make((request, url) => {
    const raw = request.body._tag === "Uint8Array" ? new TextDecoder().decode(request.body.body) : "";
    let body: unknown;
    if (raw) { try { body = JSON.parse(raw); } catch { body = raw; } }
    const headers: Record<string, string> = {};
    for (const [name, value] of Object.entries(request.headers)) headers[name.toLowerCase()] = String(value);
    const incoming: Incoming = { method: request.method, url: url.href, path: url.pathname + url.search, headers, body,
      query: typeof (body as { query?: unknown })?.query === "string" ? (body as { query: string }).query : "",
      variables: (body as { variables?: Record<string, unknown> })?.variables, index: recorded.length };
    const reply = scenario.answer(incoming);
    recorded.push({ incoming, reply });
    if (reply === "close") return Effect.die(new Error("recorder: connection closed by scenario"));
    const status = reply.status ?? 200;
    const text = status === 304 || status === 204 || reply.body === undefined ? null
      : typeof reply.body === "string" ? reply.body : JSON.stringify(reply.body);
    return Effect.succeed(HttpClientResponse.fromWeb(request, new Response(text, {
      status, headers: { ...(typeof reply.body === "string" ? {} : { "content-type": "application/json" }), ...reply.headers },
    })));
  });
  const baseHost = makeHost({ get: () => settingsWith() });
  const host = SourceControlHost.of({ ...baseHost, process: { run: (input: SourceControlProcessInput) => {
    processes.push([input.command, ...input.args]);
    const args = input.args.join(" ");
    if (input.command === "gh" && args === "config get http_unix_socket") return processSucceeded("");
    if (input.command === "gh" && args === "--version") return processSucceeded(scenario.ghVersion ?? "gh version 2.80.0 (2026-01-01)\n");
    if (scenario.process) return scenario.process(input, baseHost.process.run);
    throw new Error(`recorder: unexpected process ${input.command} ${args}`);
  } } });
  const layers = Layer.mergeAll(Layer.succeed(SourceControlHost, host), Layer.succeed(HttpClient.HttpClient, client),
    SourceControlRateLimit.layer, NodeFileSystem.layer, NodeCrypto.layerDigest);
  const managed = ManagedRuntime.make(layers);
  const scope = Scope.makeUnsafe();
  let disposed: Promise<void> | undefined;
  const runtime: ProviderRuntime = {
    build: (effect) => managed.runPromise(Scope.provide(scope)(effect)),
    run: (effect, { signal, credential, noWriteReplay }) => managed.runPromise(Effect.provideService(effect, HostRequestContext,
      { ...(credential ? { credential } : {}), ...(noWriteReplay ? { noWriteReplay: true } : {}) }), { signal }),
    dispose: () => (disposed ??= (async () => { await managed.runPromise(Scope.close(scope, Exit.void)); await managed.dispose(); })()),
  };
  return runtime;
}

/** The host-side ForgeError code HelperBackend makes of a helper wire error (helper/receive.rs). */
function hostCode(error: { code: string; acceptedRuns?: number }): string {
  if (error.code === "bad_request" || error.code === "transport") return "transport";
  if (error.code === "result_unknown") return error.acceptedRuns === undefined ? "transport" : "result_unknown";
  return error.code;
}

/**
 * The API origin as fixture text: `{{origin}}` stands for the replay server. On github.com and
 * `*.ghe.com` the API has its own host, so the whole origin is replaced. On GitHub Enterprise Server
 * the API shares the web host, so only API URLs (`/api/...`) are replaced and web URLs such as a
 * pull request's canonical `https://<host>/<owner>/<repo>/pull/<n>` stay as GitHub wrote them.
 */
function placeholders<T>(value: T, base: string, host: string): T {
  let text = JSON.stringify(value).split(TOKEN).join("{{token}}");
  text = isEnterpriseServer(host) ? text.split(base + "/api/").join("{{origin}}/api/") : text.split(base).join("{{origin}}");
  return JSON.parse(text) as T;
}

function isEnterpriseServer(host: string): boolean {
  const h = host.toLowerCase();
  return h !== "github.com" && !h.endsWith(".ghe.com");
}

export async function record(scenario: Scenario): Promise<Record<string, unknown>> {
  const recorded: Recorded[] = [];
  const processes: string[][] = [];
  const runtime = harness(scenario, recorded, processes);
  // Freeze the clock: answers carry syncedAt and time-derived budgets. The Rust test uses FIXED_NOW too.
  const RealDate = Date;
  const fixed = RealDate.parse(scenario.now ?? FIXED_NOW);
  class FixedDate extends RealDate {
    constructor(...args: unknown[]) { if (args.length === 0) super(fixed); else super(...(args as [string])); }
    static override now() { return fixed; }
  }
  globalThis.Date = FixedDate as DateConstructor;
  const restoreFetch = globalThis.fetch;
  if (scenario.fetch) {
    const answer = scenario.fetch;
    globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
      const url = new URL(typeof input === "string" || input instanceof URL ? input : input.url);
      const headers: Record<string, string> = {};
      new Headers(init?.headers).forEach((value, name) => { headers[name.toLowerCase()] = value; });
      const incoming: Incoming = { method: init?.method ?? "GET", url: url.href, path: url.pathname + url.search, headers, body: undefined, query: "", variables: undefined, index: recorded.length };
      const reply = answer(incoming);
      recorded.push({ incoming, reply });
      if (reply === "close") throw new TypeError("fetch failed");
      return new Response(reply.body === undefined ? null : typeof reply.body === "string" ? reply.body : JSON.stringify(reply.body), { status: reply.status ?? 200, ...(reply.headers === undefined ? {} : { headers: reply.headers }) });
    }) as typeof fetch;
  }
  const host = String(scenario.params.host ?? scenario.credential?.host ?? "github.com");
  const base = apiBase(host);
  const credential = { provider: "github", origin: `https://${scenario.credential?.host ?? host}`, account: scenario.credential?.account ?? "octocat",
    sourceFingerprint: "stable-fingerprint", value: TOKEN };
  let frame: { result?: unknown; error?: { code: string; acceptedRuns?: number } };
  try {
    const driver = createV1Driver(parseV1Settings(undefined), { runtime, factories: { github: (rt, signal) => makeGitHubAdapter(rt, signal) } });
    const waiters = new Map<number, (frame: any) => void>();
    const server = createServer({
      makeDriver: () => driver,
      write: (line, done) => { const parsed = JSON.parse(line); waiters.get(parsed.id)?.(parsed); done(); },
      diagnostic: () => {}, exit: () => {},
    });
    const send = (id: number, method: string, params: unknown) => new Promise<any>((resolve) => {
      waiters.set(id, resolve); server.handleLine(JSON.stringify({ id, method, params }));
    });
    try {
      const init = await send(1, "initialize", { protocol: 1, driver: "v1" });
      if (!init.result) throw new Error("recorder: initialize failed " + JSON.stringify(init));
      frame = await send(100, scenario.method, { ...scenario.params, credential });
    } finally { await server.close(); }
  } finally { globalThis.Date = RealDate; globalThis.fetch = restoreFetch; await runtime.dispose(); }
  const exchanges = recorded.map(({ incoming, reply }) => {
    const headers: Record<string, string> = {};
    for (const name of PINNED) if (incoming.headers[name] !== undefined) headers[name] = incoming.headers[name]!;
    const sameOrigin = incoming.url.startsWith(base + "/") || incoming.url === base;
    const request: Record<string, unknown> = { method: incoming.method, path: incoming.path, headers };
    if (incoming.headers["if-none-match"] === undefined && incoming.method === "GET") request.absentHeaders = ["if-none-match"];
    if (incoming.body !== undefined) {
      if (typeof incoming.body === "string") request.body = incoming.body; else request.json = incoming.body;
    }
    const response: Record<string, unknown> = reply === "close" ? { status: 200, action: "close" } : { status: reply.status ?? 200 };
    if (reply !== "close") {
      const replyHeaders = Object.entries(reply.headers ?? {}).map(([name, value]) => [name.toLowerCase(), value]);
      if (replyHeaders.length) response.headers = replyHeaders;
      if (reply.body !== undefined && reply.status !== 304 && reply.status !== 204) {
        if (typeof reply.body === "string") response.body = reply.body; else response.json = reply.body;
      }
    }
    if (!sameOrigin) throw new Error(`recorder: ${scenario.file}: request left the API origin (${incoming.method} ${incoming.url}); answer it on {{origin}}`);
    return { request, response };
  });
  const rpc: Record<string, unknown> = { method: scenario.method, params: scenario.params };
  if (frame!.error) rpc.error = hostCode(frame!.error); else rpc.result = frame!.result;
  const fixture: Record<string, unknown> = { name: scenario.name, provider: "github", rpc, exchanges };
  return placeholders(fixture, base, host);
}

async function main() {
  const args = process.argv.slice(2);
  const check = args.includes("--check");
  const files = args.filter((arg) => arg !== "--check");
  let failed = 0;
  for (const file of files) {
    const module = await import(pathToFileURL(path.resolve(import.meta.dirname, file)).href) as { scenarios: Scenario[] };
    for (const scenario of module.scenarios) {
      const fixture = await record(scenario);
      const text = JSON.stringify(fixture, null, 2) + "\n";
      if (text.includes(TOKEN)) throw new Error(`recorder: ${scenario.file} leaks the token`);
      const target = path.join(FIXTURES, scenario.file);
      if (check) {
        let current = "";
        try { current = readFileSync(target, "utf8"); } catch { /* missing */ }
        if (current !== text) { failed++; process.stderr.write(`drift: ${scenario.file}\n`); }
      } else {
        mkdirSync(path.dirname(target), { recursive: true });
        writeFileSync(target, text);
        const outcome = (fixture.rpc as { error?: string }).error ?? "ok";
        process.stdout.write(`recorded ${scenario.file} (${(fixture.exchanges as unknown[]).length} exchanges, ${outcome})\n`);
      }
    }
  }
  if (failed) process.exit(1);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) await main();
