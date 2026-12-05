// P0-01.8 (GOAT 1 #3973): session.withdraw_memory. Memory went off (or the thread's ceiling changed)
// after a session started with GOAT memory in its instructions; each engine replaces the copy it
// keeps outside the host's gated writes with the instructions built without memory.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import type { EngineEvent, InitializeParams, TurnSettings } from "../src/protocol.ts";
import { OpenCode2Session, type OpenCode2Delay } from "../src/engines/opencode2/session.ts";
import { GoatInstructionsEntry } from "../src/engines/opencode2/goatEntry.ts";
import { opencodeEngine } from "../src/engines/opencode/index.ts";
import { museEngine } from "../src/engines/muse/index.ts";
import { scriptedRuntime } from "./fakes/opencode2-session.ts";
import * as opencodeFake from "./fakes/opencode-sdk.ts";
import * as museFake from "./fakes/muse-sdk.ts";

const MEMORY = "GOAT rules\n<goat_memory>Prefers Rust</goat_memory>";
const PLAIN = { appendSystemPrompt: "GOAT rules", firstMessagePreamble: null };
const tick = () => new Promise<void>((resolve) => setImmediate(resolve));
const host = (events: EngineEvent[] = []) => ({ emit(event: EngineEvent) { events.push(event); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" });
const input = (id: string, text: string) => [{ inputId: id, text, attachments: [] }];

// OpenCode 2 keeps GOAT's instructions in the server session's "goat" instructions entry.
const v2Selection = { instanceId: "opencode", model: "test/model" };
const v2Settings: TurnSettings = { modelSelection: v2Selection, runtimeMode: "full-access" };
const v2Params: InitializeParams = { protocol: 1, engine: "opencode", threadId: "thread-v2", cwd: "/tmp", resume: null, modelSelection: v2Selection, runtimeMode: "full-access", mcp: null, instructions: { appendSystemPrompt: MEMORY, firstMessagePreamble: null }, launch: null };
const entryPuts = (fake: ReturnType<typeof scriptedRuntime>) => fake.calls.filter((call) => call.method === "session.instructions.entry.put").map((call) => call.input as { sessionID: string; key: string; value: string });

test("OpenCode 2 rewrites its goat instructions entry with the replacement, or clears it", async () => {
  const fake = scriptedRuntime(); const session = await OpenCode2Session.fromRuntime(fake.runtime, v2Params, host());
  try {
    const atStart = entryPuts(fake).length;
    await session.withdrawMemory(PLAIN);
    assert.deepEqual(entryPuts(fake).slice(atStart), [{ sessionID: session.engineRef, key: "goat", value: "GOAT rules" }]);
    await session.withdrawMemory(null);
    assert.deepEqual(entryPuts(fake).at(-1), { sessionID: session.engineRef, key: "goat", value: "" });
    // A later turn writes the entry from the replacement, never from the instructions it started with.
    const beforeTurn = entryPuts(fake).length;
    assert.equal((await session.startTurn(input("i", "hello"), v2Settings)).status, "accepted");
    assert.ok(entryPuts(fake).slice(beforeTurn).every((put) => !put.value.includes("goat_memory")), JSON.stringify(entryPuts(fake)));
  } finally { await session.shutdown(); }
});

// Review R1 P2-1: an earlier session (a host restart, a withdrawal the host could not finish) may
// have left memory in the server session's entry; a new or resumed session overwrites it at once.
test("OpenCode 2 writes its goat entry when a session starts or resumes, memory-free without memory", async () => {
  for (const [params, value] of [
    [{ ...v2Params, instructions: null }, ""],
    [{ ...v2Params, resume: "native-1", instructions: null }, ""],
    [{ ...v2Params, resume: "native-1", instructions: PLAIN }, "GOAT rules"],
    [v2Params, MEMORY],
  ] as const) {
    const fake = scriptedRuntime(); const session = await OpenCode2Session.fromRuntime(fake.runtime, params, host());
    try {
      assert.deepEqual(entryPuts(fake), [{ sessionID: session.engineRef, key: "goat", value }], JSON.stringify(params));
    } finally { await session.shutdown(); }
  }
});

// Coordinator (train 30): an OpenCode 2 server without the experimental instructions entry endpoint
// answers the start-time write with "not found". A session with no instructions has nothing there
// to withdraw, so it starts; a session that carries GOAT instructions still fails closed.
const clientError = (reason: string, status?: number) => Object.assign(new Error(status ? reason + ": " + status : reason), { name: "ClientError", reason, cause: status ? { status } : undefined });
const missingEndpoint: Array<[string, unknown]> = [
  ["a 404 page that is not JSON", clientError("UnsupportedContentType")],
  ["an undeclared 405", clientError("UnexpectedStatus", 405)],
  ["an undeclared 501", clientError("UnexpectedStatus", 501)],
  ["a JSON 404 without an OpenCode error tag", Object.assign(new Error("Not Found"), { message: "Not Found" })],
];
test("OpenCode 2 starts a session without instructions on a server without the instructions entry endpoint", async () => {
  for (const [what, error] of missingEndpoint) {
    for (const params of [{ ...v2Params, instructions: null }, { ...v2Params, resume: "native-1", instructions: null }]) {
      const fake = scriptedRuntime(); fake.failInstructions(error);
      const session = await OpenCode2Session.fromRuntime(fake.runtime, params, host()).catch((cause: unknown) => assert.fail(what + ": the start failed: " + String(cause)));
      await session.shutdown();
    }
  }
});
test("OpenCode 2 still fails the start closed when it carries instructions or the write failed for another reason", async () => {
  const cases: Array<[string, InitializeParams, unknown]> = [
    ...missingEndpoint.map(([what, error]) => ["memory, " + what, v2Params, error] as [string, InitializeParams, unknown]),
    ...missingEndpoint.map(([what, error]) => ["memory-free instructions, " + what, { ...v2Params, instructions: PLAIN }, error] as [string, InitializeParams, unknown]),
    ["no instructions, a transport failure", { ...v2Params, instructions: null }, clientError("Transport")],
    ["no instructions, a tagged OpenCode error", { ...v2Params, instructions: null }, Object.assign(new Error("session not found"), { _tag: "SessionNotFoundError" })],
  ];
  for (const [what, params, error] of cases) {
    const fake = scriptedRuntime(); fake.failInstructions(error);
    await assert.rejects(OpenCode2Session.fromRuntime(fake.runtime, params, host()), (cause: unknown) => (cause as { code?: string }).code === "start_failed", what);
  }
});

test("OpenCode 2 writes the replacement after an entry write already in flight", async () => {
  const fake = scriptedRuntime(); const session = await OpenCode2Session.fromRuntime(fake.runtime, v2Params, host());
  try {
    const atStart = entryPuts(fake).length;
    const held = fake.holdInstructions();
    const turn = session.startTurn(input("i", "hello"), v2Settings);
    await held.reached;
    const withdrawn = session.withdrawMemory(PLAIN);
    await tick();
    assert.equal(entryPuts(fake).length, atStart + 1, "the withdrawal waits for the write in flight");
    held.release();
    await withdrawn;
    assert.equal((await turn).status, "accepted");
    assert.deepEqual(entryPuts(fake).map((put) => put.value).slice(-2), [MEMORY, "GOAT rules"], "the replacement lands last");
  } finally { await session.shutdown(); }
});

// Review R1 P2-2: a write the helper gave up on (aborted at its bound) may still reach the server
// after the withdrawal's write. The withdrawal then writes the replacement again after a short
// settle, inside its 10 s bound.
test("OpenCode 2 writes the replacement again when an aborted earlier write lands after it", async () => {
  let server = "";
  const puts: Array<{ value: string; land: () => void }> = [];
  const putReached: Array<() => void> = [];
  const runtime = { client: { session: { instructions: { entry: { put(input: { value: string }) {
    // The server applies each write when `land` runs; an abort on the client side does not stop it.
    const { promise, resolve } = Promise.withResolvers<void>();
    puts.push({ value: input.value, land: () => { server = input.value; resolve(); } });
    for (const wake of putReached.splice(0)) wake();
    return promise;
  } } } } } };
  const reached = (count: number) => new Promise<void>((resolve) => { const check = () => (puts.length >= count ? resolve() : putReached.push(check)); check(); });
  const delays: Array<{ milliseconds: number; resolve: () => void }> = [];
  const wait: OpenCode2Delay = (milliseconds, signal) => new Promise<void>((resolve, reject) => {
    delays.push({ milliseconds, resolve });
    signal.addEventListener("abort", () => reject(new Error("cancelled")), { once: true });
  });
  const entry = new GoatInstructionsEntry(runtime as never, "native-1");
  const turnStart = new AbortController();
  const write = entry.write(MEMORY, turnStart.signal);
  await reached(1);
  turnStart.abort();
  await assert.rejects(write);
  const withdrawn = entry.replace("GOAT rules", wait, new AbortController().signal);
  await reached(2);
  puts[1]!.land();
  for (let i = 0; i < 5; i += 1) await tick();
  // The aborted turn-start write reaches the server only now.
  puts[0]!.land();
  for (let i = 0; i < 5; i += 1) await tick();
  const settle = delays.find((entry) => entry.milliseconds < 10_000);
  if (settle) { settle.resolve(); await reached(3); puts[2]!.land(); }
  await withdrawn;
  assert.equal(server, "GOAT rules", `the replacement is what the server keeps: ${JSON.stringify(puts.map((put) => put.value))}`);
  assert.ok(delays.some((entry) => entry.milliseconds === 10_000), "still bounded at 10 s");
});

test("OpenCode 2 bounds the entry write at 10 seconds and answers an error", async () => {
  const fake = scriptedRuntime();
  const delays: Array<{ milliseconds: number; resolve: () => void }> = [];
  const wait: OpenCode2Delay = (milliseconds, signal) => new Promise<void>((resolve, reject) => {
    delays.push({ milliseconds, resolve });
    signal.addEventListener("abort", () => reject(new Error("cancelled")), { once: true });
  });
  const session = await OpenCode2Session.fromRuntime(fake.runtime, v2Params, host(), wait);
  const held = fake.holdInstructions();
  try {
    const withdrawn = session.withdrawMemory(PLAIN);
    await held.reached;
    const bound = delays.find((entry) => entry.milliseconds === 10_000);
    assert.ok(bound, `the write is bounded at 10 s: ${JSON.stringify(delays.map((entry) => entry.milliseconds))}`);
    bound.resolve();
    await assert.rejects(withdrawn, (error: Error & { code?: string }) => error.code === "transport");
  } finally { held.release(); await session.shutdown(); }
});

// OpenCode 1.x sends GOAT's instructions as system with every prompt, steers included.
process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE = fileURLToPath(new URL("./fakes/opencode-sdk.ts", import.meta.url));
const v1Settings: TurnSettings = { modelSelection: v2Selection, runtimeMode: "full-access" };
const v1Params: InitializeParams = { protocol: 1, engine: "opencode", threadId: "thread", cwd: process.cwd(), resume: null, modelSelection: v2Selection, runtimeMode: "full-access", mcp: { url: "http://127.0.0.1:1/mcp", bearerToken: randomUUID() }, instructions: { appendSystemPrompt: MEMORY, firstMessagePreamble: "PREAMBLE <goat_memory>first</goat_memory>" }, launch: null };
const v1Prompt = () => opencodeFake.calls.findLast((call) => call.method === "prompt")?.args as { system?: string; parts: Array<{ text: string }> };

test("OpenCode 1.x replaces the instructions it sends with later prompts", async () => {
  opencodeFake.reset(); const session = await opencodeEngine.start(v1Params, host());
  try {
    await session.withdrawMemory(PLAIN);
    assert.equal((await session.startTurn(input("i", "hello"), v1Settings)).status, "accepted");
    assert.equal(v1Prompt().system, "GOAT rules");
    assert.equal(v1Prompt().parts[0]?.text, "hello", "the replacement has no first-message preamble");
  } finally { await session.shutdown(); }
  opencodeFake.reset(); const cleared = await opencodeEngine.start(v1Params, host());
  try {
    await cleared.withdrawMemory(null);
    assert.equal((await cleared.startTurn(input("i", "hello"), v1Settings)).status, "accepted");
    assert.equal(v1Prompt().system, undefined, "no instructions at all");
  } finally { await cleared.shutdown(); }
});

// Muse and Cursor prepend GOAT's instructions to the first prompt only.
const museFixture = fileURLToPath(new URL("./fakes/muse-sdk.ts", import.meta.url));
const museInit: InitializeParams = { protocol: 1, engine: "muse", threadId: "t", cwd: "/tmp", resume: null, modelSelection: { instanceId: "muse", model: "muse-example" }, runtimeMode: "full-access", mcp: { url: "http://127.0.0.1:9/mcp", bearerToken: "dummy" }, instructions: { appendSystemPrompt: MEMORY, firstMessagePreamble: "first text" }, launch: { binary: process.execPath, args: [], env: {} } };
const museSettings = { modelSelection: museInit.modelSelection, runtimeMode: museInit.runtimeMode };

test("Muse replaces the instructions it would prepend to the first prompt", async () => {
  museFake.reset(); process.env.GOAT2_ENGINE_HELPER_SDK_MUSE = museFixture;
  const events: EngineEvent[] = [];
  const session = await museEngine.start(museInit, host(events));
  try {
    await session.withdrawMemory(PLAIN);
    const started = await session.startTurn(input("i", "hello"), museSettings);
    assert.equal(started.status, "accepted");
    const sent = museFake.calls.findLast((call) => call.method === "turn/start")!.params.input as Array<{ text: string }>;
    assert.equal(sent[0]?.text, "GOAT rules");
    assert.ok(!JSON.stringify(sent).includes("goat_memory") && !JSON.stringify(sent).includes("first text"), JSON.stringify(sent));
  } finally { await session.shutdown(); delete process.env.GOAT2_ENGINE_HELPER_SDK_MUSE; }
});

const helperEntry = fileURLToPath(new URL("../src/main.ts", import.meta.url));
const cursorFixture = fileURLToPath(new URL("./fakes/cursor-sdk.ts", import.meta.url));
const cursorInit = { protocol: 1, engine: "cursor", threadId: "t", cwd: "/tmp", resume: null, modelSelection: { instanceId: "cursor", model: "auto" }, runtimeMode: "full-access", mcp: { url: "http://127.0.0.1:9/mcp", bearerToken: "fake-mcp" }, instructions: { appendSystemPrompt: MEMORY, firstMessagePreamble: "first text" }, launch: null };
const cursorSettings = { modelSelection: cursorInit.modelSelection, runtimeMode: cursorInit.runtimeMode };

async function cursorHelper(sentLog: string) {
  const child = spawn(process.execPath, [helperEntry], { env: { PATH: process.env.PATH, HOME: "/nonexistent", GOAT2_ENGINE_HELPER_SDK_CURSOR: cursorFixture, CURSOR_API_KEY: "fake-key", CURSOR_BACKEND_URL: "http://127.0.0.1:9", GOAT_TEST_SENT_LOG: sentLog }, stdio: ["pipe", "pipe", "pipe"] });
  const lines: any[] = []; const waiters: Array<() => void> = [];
  createInterface({ input: child.stdout }).on("line", (line) => { lines.push(JSON.parse(line)); for (const wake of waiters.splice(0)) wake(); });
  const waitFor = async (predicate: (line: any) => boolean) => {
    for (;;) {
      const found = lines.find(predicate); if (found) return found;
      await new Promise<void>((resolve, reject) => { const timer = setTimeout(() => reject(new Error(`timeout: ${JSON.stringify(lines)}`)), 5000); waiters.push(() => { clearTimeout(timer); resolve(); }); });
    }
  };
  let next = 0;
  const request = async (method: string, params: unknown) => { const id = ++next; child.stdin.write(JSON.stringify({ id, method, params }) + "\n"); return waitFor((line) => line.id === id); };
  return { child, request, waitFor };
}

test("Cursor replaces the instructions it would prepend to the first prompt, over the helper protocol", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-withdraw-cursor-"));
  try {
    for (const [replacement, expected] of [[PLAIN, "GOAT rules\n\nhello"], [null, "hello"]] as const) {
      const sentLog = join(dir, `sent-${expected.length}.jsonl`);
      const h = await cursorHelper(sentLog);
      try {
        await h.request("initialize", cursorInit);
        assert.deepEqual((await h.request("session.withdraw_memory", { instructions: replacement })).result, {});
        const started = (await h.request("turn.start", { inputs: input("i", "hello"), settings: cursorSettings })).result;
        assert.equal(started.status, "accepted");
        await h.waitFor((line) => line.event?.type === "turn_finished" && line.event.turnId === started.turnId);
        const sent = (await readFile(sentLog, "utf8")).trim().split("\n").map((line) => JSON.parse(line) as string);
        assert.deepEqual(sent, [expected]);
      } finally { h.child.kill(); }
    }
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test("session.withdraw_memory refuses malformed instructions", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-withdraw-bad-"));
  const h = await cursorHelper(join(dir, "sent.jsonl"));
  try {
    await h.request("initialize", cursorInit);
    assert.equal((await h.request("session.withdraw_memory", { instructions: "text" })).error?.code, "bad_request");
    assert.equal((await h.request("session.withdraw_memory", { instructions: [] })).error?.code, "bad_request");
    // Review R1 P3: params that are not an object never read as "no instructions".
    assert.equal((await h.request("session.withdraw_memory", [])).error?.code, "bad_request");
    assert.equal((await h.request("session.withdraw_memory", [{ instructions: PLAIN }])).error?.code, "bad_request");
  } finally { h.child.kill(); await rm(dir, { recursive: true, force: true }); }
});

