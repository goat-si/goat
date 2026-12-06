import assert from "node:assert/strict";
import { test } from "node:test";
import { classifyOpenCodeCliVersion, classifyOpenCodeProbeResponse, selectOpenCodeRuntime } from "../src/engines/opencode2/select.ts";
import { capabilitiesForOpenCode2, openCode2Capabilities } from "../src/engines/opencode2/capabilities.ts";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { opencodeEngine } from "../src/engines/opencode/index.ts";
import { probeOpenCode2 } from "../src/engines/opencode2/probe.ts";

test("classifies CLI versions with v1 token boundaries and prereleases", () => {
  assert.deepEqual(classifyOpenCodeCliVersion("opencode v2.0.3-rc.2 (linux)"), { generation: "v2", version: "2.0.3-rc.2" });
  assert.deepEqual(classifyOpenCodeCliVersion("opencode 1.19.4"), { generation: "v1", version: "1.19.4" });
  assert.equal(classifyOpenCodeCliVersion("build2.0.3artifact"), undefined);
  assert.equal(classifyOpenCodeCliVersion("opencode 2.0.0-01"), undefined);
});

test("requires the expected JSON server shape and recognizes unauthorized", () => {
  const data = { status: 200, contentType: "application/json; charset=utf-8", body: '{"version":"2.0.28","pid":1}' };
  assert.deepEqual(classifyOpenCodeProbeResponse("/api/info", data), { generation: "v2", version: "2.0.28" });
  assert.equal(classifyOpenCodeProbeResponse("/global/health", data), undefined);
  assert.equal(classifyOpenCodeProbeResponse("/api/info", { ...data, contentType: "text/html" }), undefined);
  assert.equal(classifyOpenCodeProbeResponse("/api/info", { ...data, status: 401 }), "unauthorized");
});

test("unavailable binary fails without exposing its path", async () => {
  await assert.rejects(selectOpenCodeRuntime({ binary: "/not-present/opencode" }), /^Error: Unable to determine OpenCode version/);
});

test("a missing CLI short-circuits both probe paths before server startup", { timeout: 1000 }, async () => {
  const launch = { binary: "/definitely-not-an-opencode-binary", args: [], env: { GOAT2_ENGINE_HELPER_SDK_OPENCODE: "", GOAT2_ENGINE_HELPER_SDK_OPENCODE2: "" } };
  const params = { protocol: 1, engine: "opencode" as const, cwd: process.cwd(), launch };
  const host = { now: () => "2026-01-01T00:00:00Z", emit() {}, log() {}, fail(reason: string) { throw new Error(reason); } };
  let starts = 0;
  const direct = await probeOpenCode2(params, host, { startRuntime: async () => { starts++; throw new Error("must not start"); } });
  const selected = await opencodeEngine.probe!(params, host);
  for (const result of [direct, selected]) { assert.equal(result.installed, false); assert.equal(result.cli, "missing"); assert.equal(result.status, "error"); }
  assert.equal(starts, 0);
});

test("version selection honors the launch arguments, cwd, and environment", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat-opencode-select-"));
  try {
    const script = join(dir, "fake.mjs");
    await writeFile(script, "if (process.argv[2] !== 'sentinel' || process.argv[3] !== '--version' || process.env.GOAT_TEST_VERSION !== '2.0.28' || process.cwd() !== process.env.GOAT_TEST_CWD) process.exit(3); console.log('opencode ' + process.env.GOAT_TEST_VERSION);\n");
    const found = await selectOpenCodeRuntime({ binary: process.execPath, args: [script, "sentinel"], cwd: dir, environment: { ...process.env, GOAT_TEST_VERSION: "2.0.28", GOAT_TEST_CWD: await realpath(dir) } });
    assert.deepEqual(found, { generation: "v2", version: "2.0.28" });
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test("version selection falls back to stderr when stdout is empty", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat-opencode-select-stderr-"));
  try {
    const script = join(dir, "fake-stderr.mjs");
    await writeFile(script, "process.stderr.write('opencode 2.0.28\\n');\n");
    const found = await selectOpenCodeRuntime({ binary: process.execPath, args: [script], cwd: dir, environment: process.env });
    assert.deepEqual(found, { generation: "v2", version: "2.0.28" });
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test("2.x capabilities match opencode2.json identically and native goals start at 2.2.5 stable", async () => {
  const native = JSON.parse(await readFile(new URL("../../../crates/goat2-engine-sdk/src/capabilities/opencode2.json", import.meta.url), "utf8"));
  assert.deepEqual(openCode2Capabilities, native);
  assert.deepEqual(capabilitiesForOpenCode2("2.0.28"), { ...native, turns: { ...native.turns, supportsNativeGoals: false } });
  assert.equal(capabilitiesForOpenCode2("2.2.5-rc.1").turns.supportsNativeGoals, false);
  assert.equal(capabilitiesForOpenCode2("2.2.5").turns.supportsNativeGoals, true);
  assert.equal(capabilitiesForOpenCode2("2.2.6-rc.1").turns.supportsNativeGoals, true);
});

test("P2-8: selectOpenCodeRuntime rejects redirects so Basic auth is never forwarded", async () => {
  let targetHits = 0;
  const target = createServer((_req, res) => {
    targetHits++;
    res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ version: "2.0.28", pid: 1 }));
  });
  await new Promise<void>((resolve) => target.listen(0, "127.0.0.1", resolve));
  const targetPort = (target.address() as AddressInfo).port;

  const redirector = createServer((_req, res) => {
    res.writeHead(302, { location: `http://127.0.0.1:${targetPort}/api/info` }).end();
  });
  await new Promise<void>((resolve) => redirector.listen(0, "127.0.0.1", resolve));
  const redirectorPort = (redirector.address() as AddressInfo).port;

  try {
    await assert.rejects(
      selectOpenCodeRuntime({ serverUrl: `http://127.0.0.1:${redirectorPort}`, serverPassword: "secret-password" }),
      /Couldn't reach the OpenCode server/,
    );
    assert.equal(targetHits, 0, "redirect target must never receive a forwarded request or Basic auth header");
  } finally {
    await new Promise<void>((resolve) => redirector.close(() => resolve()));
    await new Promise<void>((resolve) => target.close(() => resolve()));
  }
});

test("P2-8: selectOpenCodeRuntime aborts oversized streaming probe bodies over 4 MiB cap", async () => {
  const chunk = Buffer.alloc(64 * 1024, "x");
  let maxSentBytes = 0;
  let abortedEarly = false;
  const server = createServer((req, res) => {
    res.writeHead(200, { "content-type": "application/json" });
    let sent = 0;
    const targetBytes = 12 * 1024 * 1024;
    const pump = () => {
      while (!res.destroyed && sent < targetBytes) {
        sent += chunk.byteLength;
        if (sent > maxSentBytes) maxSentBytes = sent;
        if (!res.write(chunk)) {
          res.once("drain", pump);
          return;
        }
      }
      if (!res.destroyed) res.end();
    };
    req.on("close", () => {
      if (sent < targetBytes) abortedEarly = true;
    });
    pump();
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const port = (server.address() as AddressInfo).port;
  try {
    await assert.rejects(
      selectOpenCodeRuntime({ serverUrl: `http://127.0.0.1:${port}` }),
      /did not identify itself as OpenCode/,
    );
    assert.ok(
      abortedEarly || maxSentBytes < 12 * 1024 * 1024,
      `expected probe reader to abort streaming body over 4 MiB cap (sent ${maxSentBytes} bytes)`,
    );
  } finally {
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});
