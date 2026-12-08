import assert from "node:assert/strict";
import { test } from "node:test";
import { createServer } from "../src/server.ts";
import type { ForgeDriver } from "../src/protocol.ts";
const tick = () => new Promise<void>((resolve) => setImmediate(resolve));

test("same-credential snapshots are serialized and carry increasing revisions", async () => {
  const replies: Array<Record<string, unknown>> = [];
  let release!: () => void; const firstStarted = new Promise<void>((resolve) => { release = resolve; });
  let unlock!: () => void; const held = new Promise<void>((resolve) => { unlock = resolve; });
  let captures = 0;
  const driver = { getPullRequest: async () => { throw new Error("stop"); }, pauseUpdates: async () => { captures++; if (captures === 1) { release(); await held; return []; } return [{ mechanism: "primary-graphql", until: Date.now() + 60_000 }]; } } as ForgeDriver;
  const server = createServer({ makeDriver: () => driver, write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const credential = { provider: "github", origin: "https://example.test", account: "alice", sourceFingerprint: "fixture", value: "private-fixture" };
  const send = (id: number, method: string, params: unknown) => server.handleLine(JSON.stringify({ id, method, params }));
  try {
    send(1, "initialize", { protocol: 1, driver: "fake" }); await tick();
    send(2, "pr.get", { cwd: "/repo", host: "example.test", repository: "a/b", number: 1, credential }); await firstStarted;
    send(3, "pr.get", { cwd: "/repo", host: "example.test", repository: "a/b", number: 2, credential }); await tick();
    assert.equal(captures, 1, "a second snapshot must not race the first");
    unlock();
    for (let i = 0; i < 20 && !replies.some((r) => r.id === 3); i++) await tick();
    const first = replies.find((r) => r.id === 2); const second = replies.find((r) => r.id === 3);
    assert.ok(first && second); assert.ok(Number(first.snapshotRevision) < Number(second.snapshotRevision));
    assert.ok(!JSON.stringify(replies).includes("private-fixture"));
  } finally { unlock(); await server.close(); }
});

test("a blocked snapshot for one credential does not block another", async () => {
  const replies: Array<Record<string, unknown>> = [];
  let started!: () => void; const entered = new Promise<void>((resolve) => { started = resolve; });
  let release!: () => void; const held = new Promise<void>((resolve) => { release = resolve; });
  const driver = { getPullRequest: async () => { throw new Error("stop"); }, pauseUpdates: async (credential: { account: string }) => { if (credential.account === "alice") { started(); await held; } return []; } } as ForgeDriver;
  const server = createServer({ makeDriver: () => driver, write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const credential = { provider: "github", origin: "https://example.test", account: "alice", sourceFingerprint: "fixture", value: "private-fixture" };
  const send = (id: number, params: unknown) => server.handleLine(JSON.stringify({ id, method: "pr.get", params }));
  try {
    server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fake" } })); await tick();
    send(2, { cwd: "/repo", host: "example.test", repository: "a/b", number: 1, credential }); await entered;
    send(3, { cwd: "/repo", host: "example.test", repository: "a/b", number: 2, credential: { ...credential, account: "bob", value: "other-fixture" } });
    for (let i = 0; i < 20 && !replies.some((r) => r.id === 3); i++) await tick();
    assert.ok(replies.some((r) => r.id === 3)); assert.ok(!replies.some((r) => r.id === 2));
  } finally { release(); await server.close(); }
});
