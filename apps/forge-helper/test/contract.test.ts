import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import type { PullRequestSummary } from "@goat2/contracts-rs";

import { FakeForgeDriver } from "../src/fake.ts";
import { createFramer } from "../src/framer.ts";
import { MAX_FRAME_LENGTH, MAX_PENDING, MAX_WRITER_FRAMES, type ForgeDriver } from "../src/protocol.ts";
import { createServer, type ServerOptions } from "../src/server.ts";
import { isDetail, isSummary, parseFakeOptions, parsePullRequestKey } from "../src/validation.ts";

const key = { cwd: "/repo", host: "example.test", repository: "org/repo", number: 7 };
const summary: PullRequestSummary = {
  host: key.host, repository: key.repository, number: key.number, url: "https://example.test/pr/7",
  state: "open", title: "title", headBranch: "head", baseBranch: "main", isDraft: false,
  updatedAt: null, syncedAt: "now", author: { login: "a", name: null, avatarUrl: null },
};
const init = { protocol: 1, driver: "fake" };
const tick = () => new Promise<void>((resolve) => setImmediate(resolve));

function harness(driver: ForgeDriver, extra: Partial<ServerOptions> = {}) {
  const responses: Array<Record<string, unknown>> = [];
  const diagnostics: string[] = [];
  const exits: number[] = [];
  const server = createServer({
    makeDriver: (name) => name === "fake" ? driver : undefined,
    write: (line, done) => { responses.push(JSON.parse(line) as Record<string, unknown>); done(); },
    diagnostic: (message) => diagnostics.push(message),
    exit: (code) => exits.push(code),
    ...extra,
  });
  const send = (id: number, method: string, params?: unknown) => server.handleLine(JSON.stringify({ id, method, params }));
  return { server, responses, diagnostics, exits, send };
}
const error = (code: string, message: string) => ({ code, message });

test("detail merge fields validate as optional string and u32", () => {
  assert.equal(isDetail({ summary }), true);
  for (const behindBy of [0, 1, 4_294_967_295]) assert.equal(isDetail({ summary, mergeStateStatus: "FUTURE_STATE", behindBy }), true);
  for (const behindBy of [-1, 0.5, 4_294_967_296, null, "1"]) assert.equal(isDetail({ summary, behindBy }), false);
  for (const mergeStateStatus of [null, 1, false]) assert.equal(isDetail({ summary, mergeStateStatus }), false);
});

test("pr.detail sends merge state fields through the closed response boundary", async () => {
  const detail = { summary, mergeStateStatus: "BLOCKED", behindBy: 2 };
  const h = harness({ getPullRequest: async () => summary, getPullRequestDetail: async () => detail });
  h.send(1, "initialize", init);
  await tick();
  h.send(2, "pr.detail", key);
  await tick();
  assert.deepEqual(h.responses.find((r) => r.id === 2)?.result, detail);
  await h.server.close();
});

test("byte framing accepts exact cap, split UTF-8 and CRLF, rejects over-cap and incomplete UTF-8", () => {
  const lines: string[] = [];
  const diagnostics: string[] = [];
  const framer = createFramer((line) => lines.push(line), (message) => diagnostics.push(message));
  const exact = Buffer.from("é".repeat(MAX_FRAME_LENGTH / 2));
  framer.feed(exact.subarray(0, 1));
  framer.feed(exact.subarray(1));
  framer.feed(Buffer.from("\n"));
  framer.feed(Buffer.concat([exact, Buffer.from("x\nvalid\r\n"), Buffer.from([0xf0, 0x9f])]));
  framer.end();
  assert.equal(Buffer.byteLength(lines[0]!), MAX_FRAME_LENGTH);
  assert.equal(lines[0], exact.toString("utf8"));
  assert.equal(lines[1], "valid\r");
  assert.deepEqual(diagnostics, ["Dropping oversized frame", "Dropping malformed UTF-8 frame"]);
});

test("summary and key schemas enforce closed fields, nullability, identity ranges and u32 boundaries", () => {
  assert.equal(isSummary({ ...summary, state: "future-state", additions: 4_294_967_295, deletions: 0, changedFiles: 3 }), true);
  assert.equal(parsePullRequestKey({ ...key, number: 4_294_967_295 }).number, 4_294_967_295);
  for (const number of [-1, 0, 0.5, 4_294_967_296, Number.MAX_SAFE_INTEGER + 1]) {
    assert.throws(() => parsePullRequestKey({ ...key, number }));
    assert.equal(isSummary({ ...summary, number }), false);
  }
  for (const field of ["additions", "deletions", "changedFiles"]) {
    for (const value of [-1, 0.5, 4_294_967_296, null]) assert.equal(isSummary({ ...summary, [field]: value }), false);
  }
  for (const bad of [
    { ...summary, updatedAt: undefined }, { ...summary, author: null }, { ...summary, author: { login: "a", name: null } },
    { ...summary, author: { login: "a", name: null, avatarUrl: null, isBot: null } },
    { ...summary, author: { login: "a", name: null, avatarUrl: null, unknown: true } },
    { ...summary, checksState: null }, { ...summary, extra: true },
  ]) assert.equal(isSummary(bad), false);
  assert.throws(() => parseFakeOptions({ pullRequests: [summary], unknown: true }));
  assert.throws(() => parsePullRequestKey({ ...key, unknown: true }));
});

test("closed request envelopes and unsafe IDs fail without reflecting payloads", async () => {
  const h = harness(new FakeForgeDriver());
  h.server.handleLine('{"id":1,"method":"initialize","params":{"protocol":1,"driver":"fake"},"canary":"secret"}');
  h.server.handleLine('{"id":1.5,"method":"initialize"}');
  h.server.handleLine('{"id":9007199254740992,"method":"initialize"}');
  h.send(2, "initialize", { ...init, canary: "secret" });
  h.send(3, "initialize", init);
  await tick();
  h.send(4, "pr.get", { ...key, canary: "secret" });
  h.send(5, "shutdown", { canary: "secret" });
  await tick();
  for (const id of [1, 2, 4, 5]) assert.deepEqual(h.responses.find((r) => r.id === id)?.error, error("bad_request", "Invalid request"));
  assert.equal(h.diagnostics.length, 2);
  assert.doesNotMatch(JSON.stringify([h.responses, h.diagnostics]), /secret|canary/);
  await h.server.close();
});

test("duplicate outstanding ID rejects the duplicate while preserving the original", async () => {
  let resolve!: (value: PullRequestSummary) => void;
  const h = harness({ getPullRequest: () => new Promise((done) => { resolve = done; }) });
  h.send(1, "initialize", init);
  await tick();
  h.send(2, "pr.get", key);
  h.send(2, "pr.get", key);
  resolve(summary);
  await tick();
  const frames = h.responses.filter((r) => r.id === 2);
  assert.deepEqual(frames, [
    { id: 2, error: error("bad_request", "Invalid request") }, { id: 2, result: summary },
  ]);
  await h.server.close();
});

test("abortable fake reports cancellation once and suppresses late completion", async () => {
  const fake = new FakeForgeDriver({ pullRequests: [summary], delayMs: 30 });
  const h = harness(fake);
  h.send(1, "initialize", init);
  await tick();
  h.send(2, "pr.get", key);
  h.send(3, "cancel", { targetId: 2 });
  await tick();
  assert.deepEqual(h.responses.find((r) => r.id === 2)?.error, error("cancelled", "Forge request cancelled"));
  assert.deepEqual(h.responses.find((r) => r.id === 3)?.result, {});
  assert.equal(fake.callCount, 1);
  assert.equal(fake.cancelCount, 1);
  await new Promise((resolve) => setTimeout(resolve, 40));
  assert.equal(h.responses.filter((r) => r.id === 2).length, 1);
  await h.server.close();
});

test("shutdown waits for a cancelled driver to settle before responses flush", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let resolve!: (value: PullRequestSummary) => void;
  let signal!: AbortSignal;
  const h = harness({ getPullRequest: (_key, received) => {
    signal = received!;
    return new Promise((done) => { resolve = done; });
  } }, { shutdownGraceMs: 1000 });
  h.send(1, "initialize", init);
  await tick();
  h.send(2, "pr.get", key);
  h.send(3, "cancel", { targetId: 2 });
  await tick();
  assert.equal(signal.aborted, true);
  assert.equal(h.responses.some((r) => r.id === 2 || r.id === 3), false);

  h.send(4, "shutdown", {});
  await tick();
  assert.deepEqual(h.exits, []);
  assert.equal(h.responses.some((r) => r.id === 4), false);
  t.mock.timers.tick(999);
  await tick();
  assert.deepEqual(h.exits, []);

  resolve(summary);
  await tick();
  assert.deepEqual(h.responses.find((r) => r.id === 2)?.error, error("cancelled", "Forge request cancelled"));
  assert.deepEqual(h.responses.find((r) => r.id === 3)?.result, {});
  assert.deepEqual(h.responses.find((r) => r.id === 4)?.result, {});
  assert.equal(h.responses.filter((r) => r.id === 2).length, 1);
  assert.deepEqual(h.exits, [0]);
});

test("shutdown deadline bounds a cancelled driver that ignores abort", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let resolve!: (value: PullRequestSummary) => void;
  const h = harness({ getPullRequest: () => new Promise((done) => { resolve = done; }) }, { shutdownGraceMs: 1000 });
  h.send(1, "initialize", init);
  await tick();
  h.send(2, "pr.get", key);
  h.send(3, "cancel", { targetId: 2 });
  await tick();
  h.send(4, "shutdown", {});
  await tick();
  assert.deepEqual(h.exits, []);
  t.mock.timers.tick(999);
  await tick();
  assert.deepEqual(h.exits, []);
  t.mock.timers.tick(1);
  await tick();
  assert.deepEqual(h.responses.find((r) => r.id === 4)?.result, {});
  assert.deepEqual(h.exits, [0]);
  resolve(summary);
  await tick();
  assert.equal(h.responses.filter((r) => r.id === 2).length, 0);
  assert.deepEqual(h.exits, [0]);
});

test("EOF also waits for a cancelled driver before its response flushes", async () => {
  let resolve!: (value: PullRequestSummary) => void;
  const h = harness({ getPullRequest: () => new Promise((done) => { resolve = done; }) });
  h.send(1, "initialize", init);
  await tick();
  h.send(2, "pr.get", key);
  h.send(3, "cancel", { targetId: 2 });
  await tick();
  const closed = h.server.close();
  await tick();
  assert.deepEqual(h.exits, []);
  resolve(summary);
  await closed;
  assert.equal(h.responses.filter((r) => r.id === 2).length, 1);
  assert.deepEqual(h.exits, [0]);
});

test("a blocked shutdown reply still exits with failure at the cancelled driver's deadline", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let resolve!: (value: PullRequestSummary) => void;
  const writes: Array<Record<string, unknown>> = [];
  const h = harness({ getPullRequest: () => new Promise((done) => { resolve = done; }) }, {
    shutdownGraceMs: 1000,
    write: (line, done) => {
      const frame = JSON.parse(line) as Record<string, unknown>;
      writes.push(frame);
      if (frame.id !== 4) done();
    },
  });
  h.send(1, "initialize", init);
  await tick();
  h.send(2, "pr.get", key);
  h.send(3, "cancel", { targetId: 2 });
  await tick();
  h.send(4, "shutdown", {});
  await tick();
  assert.deepEqual(h.exits, []);
  t.mock.timers.tick(1000);
  await tick();
  assert.deepEqual(writes.map((frame) => frame.id), [1, 4]);
  assert.deepEqual(h.exits, [1]);
  resolve(summary);
  await tick();
  assert.equal(writes.filter((frame) => frame.id === 2).length, 0);
});

test("writer failure ends an EOF drain even if a cancelled driver never settles", async () => {
  let resolve!: (value: PullRequestSummary) => void;
  const h = harness({ getPullRequest: () => new Promise((done) => { resolve = done; }) }, {
    write: (line, done) => {
      const frame = JSON.parse(line) as Record<string, unknown>;
      done(frame.id === 4 ? new Error("writer failed") : undefined);
    },
  });
  h.send(1, "initialize", init);
  await tick();
  h.send(2, "pr.get", key);
  h.send(3, "cancel", { targetId: 2 });
  await tick();
  const closed = h.server.close();
  await tick();
  assert.deepEqual(h.exits, []);
  h.send(4, "pr.get", key);
  await closed;
  assert.deepEqual(h.exits, [1]);
  assert.deepEqual(h.diagnostics, ["Output stream failed"]);
  resolve(summary);
  await tick();
  assert.deepEqual(h.exits, [1]);
});

test("pending and cancelled-but-unsettled calls share the 64-entry admission bound", async () => {
  const resolves: Array<(value: PullRequestSummary) => void> = [];
  const driver: ForgeDriver = { getPullRequest: () => new Promise((resolve) => resolves.push(resolve)) };
  const h = harness(driver);
  h.send(1, "initialize", init);
  await tick();
  for (let i = 0; i < MAX_PENDING; i += 1) h.send(10 + i, "pr.get", key);
  h.send(100, "pr.get", key);
  assert.deepEqual(h.responses.find((r) => r.id === 100)?.error, error("busy", "Forge helper busy"));
  for (let i = 0; i < MAX_PENDING; i += 1) h.send(200 + i, "cancel", { targetId: 10 + i });
  await tick();
  h.send(400, "pr.get", key);
  assert.deepEqual(h.responses.find((r) => r.id === 400)?.error, error("busy", "Forge helper busy"));
  assert.equal(resolves.length, MAX_PENDING);
  for (const resolve of resolves) resolve(summary);
  await tick();
  h.send(401, "pr.get", key);
  assert.equal(resolves.length, MAX_PENDING + 1);
  resolves.at(-1)!(summary);
  await tick();
  assert.equal(h.responses.filter((r) => typeof r.id === "number" && r.id >= 10 && r.id < 10 + MAX_PENDING).length, MAX_PENDING);
  assert.ok(h.responses.filter((r) => typeof r.id === "number" && r.id >= 10 && r.id < 10 + MAX_PENDING).every((r) => (r.error as { code: string }).code === "cancelled"));
  await h.server.close();
});

test("output validates identity and turns malformed or oversized results into fixed errors", async () => {
  let value: PullRequestSummary = { ...summary, host: "other.test" };
  const h = harness({ getPullRequest: async () => value });
  h.send(1, "initialize", init);
  await tick();
  h.send(2, "pr.get", key);
  await tick();
  value = { ...summary, additions: 4_294_967_296 };
  h.send(3, "pr.get", key);
  await tick();
  value = { ...summary, title: "" };
  const emptySize = Buffer.byteLength(JSON.stringify({ id: 4, result: value }));
  value = { ...value, title: "x".repeat(MAX_FRAME_LENGTH - emptySize) };
  h.send(4, "pr.get", key);
  await tick();
  const exact = h.responses.find((r) => r.id === 4)!;
  assert.equal(Buffer.byteLength(JSON.stringify(exact)), MAX_FRAME_LENGTH);
  value = { ...value, title: `${value.title}x` };
  h.send(5, "pr.get", key);
  await tick();
  for (const id of [2, 3, 5]) assert.deepEqual(h.responses.find((r) => r.id === id)?.error, error("transport", "Forge request failed"));
  await h.server.close();
});

test("a blocked writer cannot outlive the shutdown deadline", async () => {
  const h = harness(new FakeForgeDriver(), { write: () => {}, shutdownGraceMs: 10 });
  h.send(1, "initialize", init);
  h.send(2, "shutdown", {});
  await new Promise((resolve) => setTimeout(resolve, 30));
  assert.deepEqual(h.exits, [1]);
});

test("a saturated writer terminates rather than growing its queue", () => {
  const h = harness(new FakeForgeDriver(), { write: () => {} });
  for (let i = 0; i <= MAX_WRITER_FRAMES; i += 1) h.send(i, "bogus", {});
  assert.deepEqual(h.exits, [1]);
  assert.deepEqual(h.diagnostics, ["Output queue full"]);
});

test("write failures produce fixed diagnostics without echoing exception text", async () => {
  const h = harness(new FakeForgeDriver(), { write: () => { throw new Error("secret-writer-canary"); } });
  h.send(1, "initialize", init);
  await tick();
  assert.deepEqual(h.exits, [1]);
  assert.deepEqual(h.diagnostics, ["Output stream failed"]);
  assert.doesNotMatch(JSON.stringify(h.diagnostics), /secret-writer-canary/);
});

test("EOF drains direct error responses before exit", async () => {
  const writes: Array<() => void> = [];
  const h = harness(new FakeForgeDriver(), { write: (_line, done) => { writes.push(done); } });
  h.send(1, "bogus", {});
  const closed = h.server.close();
  await tick();
  assert.deepEqual(h.exits, []);
  writes[0]!();
  await closed;
  assert.deepEqual(h.exits, [0]);
});

test("the supervised fixture executes seeded calls and raw fixture can produce an invalid response", async () => {
  const child = spawn(process.execPath, [fileURLToPath(new URL("./fixtures/supervised-main.ts", import.meta.url))], { stdio: ["pipe", "pipe", "pipe"] });
  let output = "";
  child.stdout.on("data", (chunk: Buffer) => { output += chunk.toString(); });
  child.stdin.end([
    { id: 1, method: "initialize", params: { ...init, fake: { pullRequests: [summary] } } },
    { id: 2, method: "pr.get", params: key },
    { id: 3, method: "shutdown", params: {} },
  ].map((frame) => JSON.stringify(frame)).join("\n") + "\n");
  const [code] = await once(child, "close");
  assert.equal(code, 0);
  const frames = output.trim().split("\n").map((line) => JSON.parse(line) as Record<string, unknown>);
  assert.deepEqual(frames.find((frame) => frame.id === 2)?.result, summary);
  const raw = spawnSync(process.execPath, [fileURLToPath(new URL("./fixtures/raw-main.ts", import.meta.url)), "--mode", "wrong_identity,valid"], {
    input: [
      { id: 1, method: "initialize", params: init }, { id: 2, method: "pr.get", params: key },
      { id: 3, method: "pr.get", params: key },
    ].map((frame) => JSON.stringify(frame)).join("\n") + "\n", encoding: "utf8",
  });
  assert.equal(raw.status, 0);
  const rawFrames = raw.stdout.trim().split("\n").map((line) => JSON.parse(line) as { result: { number?: number } });
  assert.equal(rawFrames[1]?.result.number, 8);
  assert.equal(rawFrames[2]?.result.number, 7);
});

test("fixture records call and abort events and can crash on a selected request", async () => {
  const root = join(homedir(), ".cache", "goat2", "scratch", "forge");
  mkdirSync(root, { recursive: true });
  const directory = mkdtempSync(join(root, "node-fixture-"));
  try {
    const eventFile = join(directory, "events.jsonl");
    const fixture = fileURLToPath(new URL("./fixtures/supervised-main.ts", import.meta.url));
    const config = JSON.stringify({ eventFile, delayMs: 1000 });
    const child = spawn(process.execPath, [fixture, "--config", config], { stdio: ["pipe", "pipe", "pipe"] });
    let output = "";
    child.stdout.on("data", (chunk: Buffer) => { output += chunk.toString(); });
    child.stdin.end([
      { id: 1, method: "initialize", params: { ...init, fake: { pullRequests: [summary] } } },
      { id: 2, method: "pr.get", params: key }, { id: 3, method: "cancel", params: { targetId: 2 } },
      { id: 4, method: "shutdown" },
    ].map((frame) => JSON.stringify(frame)).join("\n") + "\n");
    const [code] = await once(child, "close");
    assert.equal(code, 0);
    const frames = output.trim().split("\n").map((line) => JSON.parse(line) as Record<string, unknown>);
    assert.deepEqual(frames.find((frame) => frame.id === 2)?.error, error("cancelled", "Forge request cancelled"));
    const events = readFileSync(eventFile, "utf8").trim().split("\n").map((line) => JSON.parse(line) as { event: string });
    assert.deepEqual(events.map((item) => item.event), ["spawn", "initialize", "call", "cancel"]);
    const crashed = spawnSync(process.execPath, [fixture, "--config", JSON.stringify({ crashOnGet: 7 })], {
      input: [
        { id: 1, method: "initialize", params: init }, { id: 2, method: "pr.get", params: key },
      ].map((frame) => JSON.stringify(frame)).join("\n") + "\n", encoding: "utf8",
    });
    assert.equal(crashed.status, 17);
    const stateFile = join(directory, "raw-state");
    const rawFixture = fileURLToPath(new URL("./fixtures/raw-main.ts", import.meta.url));
    const rawInput = JSON.stringify({ id: 1, method: "pr.get", params: key }) + "\n";
    const runRaw = () => spawnSync(process.execPath, [rawFixture, "--mode", "wrong_identity,valid", "--state-file", stateFile], {
      input: rawInput, encoding: "utf8",
    });
    const first = runRaw();
    const next = runRaw();
    assert.equal(first.status, 0);
    assert.equal(next.status, 0);
    assert.equal((JSON.parse(first.stdout) as { result: { number: number } }).result.number, 8);
    assert.equal((JSON.parse(next.stdout) as { result: { number: number } }).result.number, 7);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
test("repeated cancels of one unsettled request are refused instead of accumulating", async () => {
  let resolve!: (value: PullRequestSummary) => void;
  // Ignores abort, so the target stays unsettled while cancels arrive.
  const driver: ForgeDriver = { getPullRequest: () => new Promise((r) => { resolve = r; }) };
  const h = harness(driver);
  h.send(1, "initialize", init);
  await tick();
  h.send(2, "pr.get", key);
  await tick();
  h.send(3, "cancel", { targetId: 2 });
  for (let i = 0; i < 1000; i += 1) h.send(1000 + i, "cancel", { targetId: 2 });
  await tick();
  const repeated = h.responses.filter((r) => typeof r.id === "number" && r.id >= 1000);
  assert.equal(repeated.length, 1000);
  assert.ok(repeated.every((r) => (r.error as { code: string } | undefined)?.code === "busy"));
  assert.equal(h.responses.find((r) => r.id === 3), undefined);
  resolve(summary);
  await tick();
  await tick();
  assert.deepEqual(h.responses.find((r) => r.id === 2)?.error, error("cancelled", "Forge request cancelled"));
  assert.deepEqual(h.responses.filter((r) => r.id === 3), [{ id: 3, result: {} }]);
  await h.server.close();
});

test("all 64 cancelled targets get one acknowledgement each, after their own cancelled response", async () => {
  const resolves: Array<(value: PullRequestSummary) => void> = [];
  const h = harness({ getPullRequest: () => new Promise((resolve) => resolves.push(resolve)) });
  h.send(1, "initialize", init);
  await tick();
  for (let i = 0; i < MAX_PENDING; i += 1) h.send(10 + i, "pr.get", key);
  for (let i = 0; i < MAX_PENDING; i += 1) h.send(200 + i, "cancel", { targetId: 10 + i });
  await tick();
  // No acknowledgement may precede its target's settlement.
  assert.equal(h.responses.filter((r) => typeof r.id === "number" && r.id >= 200).length, 0);
  // Settle in reverse order: each ack must follow its own target, whatever the order.
  for (const resolve of [...resolves].reverse()) resolve(summary);
  await tick();
  await tick();
  const position = (id: number) => h.responses.findIndex((r) => r.id === id);
  for (let i = 0; i < MAX_PENDING; i += 1) {
    assert.deepEqual(h.responses.filter((r) => r.id === 200 + i), [{ id: 200 + i, result: {} }]);
    assert.deepEqual(h.responses.filter((r) => r.id === 10 + i), [{ id: 10 + i, error: error("cancelled", "Forge request cancelled") }]);
    assert.ok(position(10 + i) < position(200 + i), `ack ${200 + i} precedes target ${10 + i}`);
  }
  await h.server.close();
});

test("a duplicate of a waiting cancel ID is refused and the original acknowledgement still arrives once", async () => {
  let resolve!: (value: PullRequestSummary) => void;
  const h = harness({ getPullRequest: () => new Promise((done) => { resolve = done; }) });
  h.send(1, "initialize", init);
  await tick();
  h.send(2, "pr.get", key);
  h.send(3, "cancel", { targetId: 2 });
  h.send(3, "cancel", { targetId: 2 });
  h.send(3, "pr.get", key);
  await tick();
  assert.deepEqual(h.responses.filter((r) => r.id === 3), [
    { id: 3, error: error("bad_request", "Invalid request") }, { id: 3, error: error("bad_request", "Invalid request") },
  ]);
  resolve(summary);
  await tick();
  await tick();
  assert.deepEqual(h.responses.filter((r) => r.id === 3).slice(2), [{ id: 3, result: {} }]);
  assert.equal(h.responses.filter((r) => r.id === 2).length, 1);
  await h.server.close();
});

test("a blocked writer delays the cancel acknowledgement until the target response has flushed", async () => {
  let resolve!: (value: PullRequestSummary) => void;
  const flushes: Array<() => void> = [];
  const written: Array<Record<string, unknown>> = [];
  const h = harness({ getPullRequest: () => new Promise((done) => { resolve = done; }) }, {
    write: (line, done) => { written.push(JSON.parse(line) as Record<string, unknown>); flushes.push(() => done()); },
  });
  h.send(1, "initialize", init);
  await tick();
  flushes.shift()!();
  h.send(2, "pr.get", key);
  h.send(3, "cancel", { targetId: 2 });
  resolve(summary);
  await tick();
  await tick();
  assert.deepEqual(written.slice(1), [{ id: 2, error: error("cancelled", "Forge request cancelled") }]);
  // The target frame is written but not flushed: the ack must still wait.
  await tick();
  assert.equal(written.some((r) => r.id === 3), false);
  flushes.shift()!();
  await tick();
  await tick();
  assert.deepEqual(written.at(-1), { id: 3, result: {} });
  flushes.shift()!();
  const closing = h.server.close();
  await tick();
  while (flushes.length) flushes.shift()!();
  await closing;
});

test("a late completion after cancel is suppressed and its ID stays reserved until the driver settles", async () => {
  let resolve!: (value: PullRequestSummary) => void;
  let aborted = false;
  const h = harness({
    getPullRequest: (_key, signal) => new Promise((done) => { signal?.addEventListener("abort", () => { aborted = true; }); resolve = done; }),
  });
  h.send(1, "initialize", init);
  await tick();
  h.send(2, "pr.get", key);
  h.send(3, "cancel", { targetId: 2 });
  await tick();
  assert.equal(aborted, true);
  // The driver has not settled: reusing its ID is refused.
  h.send(2, "pr.get", key);
  await tick();
  assert.deepEqual(h.responses.filter((r) => r.id === 2), [{ id: 2, error: error("bad_request", "Invalid request") }]);
  resolve(summary);
  await tick();
  await tick();
  const target = h.responses.filter((r) => r.id === 2);
  assert.deepEqual(target.slice(1), [{ id: 2, error: error("cancelled", "Forge request cancelled") }]);
  assert.equal(target.some((r) => r.result !== undefined), false);
  assert.deepEqual(h.responses.filter((r) => r.id === 3), [{ id: 3, result: {} }]);
  await h.server.close();
});


test("detail closing issues accept bounded known fields and reject malformed values", () => {
  const issue = { number: 7, title: "Issue", state: "open", url: "https://github.com/other/repo/issues/7", repository: "other/repo" };
  const detail = { summary, closingIssues: { totalCount: 11, issues: [issue] } };
  assert.equal(isDetail(detail), true);
  assert.equal(isDetail({ summary }), true);
  for (const invalid of [null, { totalCount: 0, issues: [issue] }, { totalCount: 1, issues: [{ ...issue, state: "unknown" }] }, { totalCount: 1, issues: [{ ...issue, number: 0 }] }, { totalCount: 1, issues: [{ ...issue, extra: true }] }, { totalCount: 11, issues: Array(11).fill(issue) }]) assert.equal(isDetail({ summary, closingIssues: invalid }), false);
});
