import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { isReservedOpenCodeMcpName } from "../src/engines/opencode/goatMcpConfig.ts";
import { opencodeEngine } from "../src/engines/opencode/index.ts";
import { cuaMcpServerName, goatMcpServerName } from "../src/engines/opencode2/permissions.ts";
import { OpenCode2Session } from "../src/engines/opencode2/session.ts";
import type { EngineEvent, ExternalMcpServer, InitializeParams, TurnSettings } from "../src/protocol.ts";
import * as fakeSdk from "./fakes/opencode-sdk.ts";
import { scriptedRuntime } from "./fakes/opencode2-session.ts";

process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE = fileURLToPath(
  new URL("./fakes/opencode-sdk.ts", import.meta.url),
);

function httpServer(providerName: string, url = `https://${providerName.replace(/[^a-z0-9]/gi, "x") || "x"}.example/mcp`): ExternalMcpServer {
  return {
    name: providerName || "empty",
    providerName,
    transport: "http",
    url,
    headers: {},
  };
}

test("isReservedOpenCodeMcpName rejects reserved names, prefixes, whitespace, and unsafe characters", () => {
  const reserved = [
    "",
    "   ",
    "\t\n",
    " linear",
    "linear ",
    "my server",
    "goat",
    "GOAT",
    "Goat",
    "goat-direct",
    "GOAT-thread-1",
    "goat_internal",
    "GOAT_ADMIN",
    "cua-driver",
    "CUA-DRIVER",
    "cua_driver",
    "CUA_DRIVER",
    "cua-driver-1234",
    "CUA-Driver-abcd",
    "cua_driver_1234",
    "CUA_DRIVER_XYZ",
    "cua-driver_mixed",
    "cua_driver-mixed",
    "mcp*",
    "mcp?",
    "mcp[0]",
    "mcp{a,b}",
    "../escape",
    "dir/server",
    "dir\\server",
    "bad\u0000name",
  ];
  for (const name of reserved) {
    assert.equal(isReservedOpenCodeMcpName(name), true, `expected reserved: ${JSON.stringify(name)}`);
  }
});

test("isReservedOpenCodeMcpName accepts valid user MCP server names", () => {
  const allowed = [
    "fs_goat",
    "linear_goat",
    "github",
    "postgres-prod",
    "goatkeeper",
    "cua-helper",
    "my.server",
    "context7",
    "mcp_123",
  ];
  for (const name of allowed) {
    assert.equal(isReservedOpenCodeMcpName(name), false, `expected allowed: ${JSON.stringify(name)}`);
  }
});

test("OpenCode session filters reserved and unsafe external MCP names before mcp.add", async () => {
  fakeSdk.reset();
  const events: EngineEvent[] = [];
  const host = {
    emit(event: EngineEvent) {
      events.push(event);
    },
    log() {},
    fail(reason: string) {
      throw new Error(reason);
    },
    now: () => "2026-01-01T00:00:00Z",
  };
  const params: InitializeParams = {
    protocol: 1,
    engine: "opencode",
    threadId: "thread-prefix-guard",
    cwd: process.cwd(),
    resume: null,
    modelSelection: { instanceId: "opencode", model: "test/model" },
    runtimeMode: "full-access",
    mcp: { url: "http://127.0.0.1:4242/mcp", bearerToken: randomUUID() },
    instructions: null,
    launch: null,
    externalMcpServers: [
      httpServer("valid_fs_goat"),
      httpServer(""),
      httpServer("   "),
      httpServer("GOAT"),
      httpServer("goat-direct"),
      httpServer("GOAT_custom"),
      httpServer("cua-driver"),
      httpServer("CUA-DRIVER-abc"),
      httpServer("cua_driver_xyz"),
      httpServer("wild*card"),
      httpServer("../traversal"),
      httpServer("linear_goat"),
    ],
  };

  const session = await opencodeEngine.start(params, host);
  try {
    const added = fakeSdk.calls
      .filter((call) => call.method === "mcp.add")
      .map((call) => (call.args as { name: string }).name);
    assert.deepEqual(added, ["valid_fs_goat", "linear_goat", "goat"]);
  } finally {
    await session.shutdown();
  }
});

test("OpenCode 2 session filters reserved prefixes and per-thread GOAT/CUA names before mcp.add", async () => {
  const fake = scriptedRuntime();
  const events: EngineEvent[] = [];
  const host = {
    emit(event: EngineEvent) {
      events.push(event);
    },
    log() {},
    fail(reason: string) {
      throw new Error(reason);
    },
    now: () => "2026-01-01T00:00:00Z",
  };
  const threadId = "thread-prefix-v2";
  const modelSelection = { instanceId: "opencode", model: "test/model" };
  const settings: TurnSettings = { modelSelection, runtimeMode: "full-access" };
  const perThreadGoat = goatMcpServerName(threadId);
  const perThreadCua = cuaMcpServerName(threadId);

  const session = await OpenCode2Session.fromRuntime(
    fake.runtime,
    {
      protocol: 1,
      engine: "opencode",
      threadId,
      cwd: "/tmp",
      resume: null,
      modelSelection,
      runtimeMode: "full-access",
      mcp: { url: "http://127.0.0.1:4242/mcp", bearerToken: randomUUID() },
      instructions: null,
      launch: null,
      externalMcpServers: [
        httpServer("valid_fs_goat"),
        httpServer(""),
        httpServer("Goat"),
        httpServer("GOAT_custom"),
        httpServer(perThreadGoat),
        httpServer(perThreadCua),
        httpServer("CUA_DRIVER_override"),
        httpServer("bad/path"),
        httpServer("bad*glob"),
        httpServer("linear_goat"),
      ],
    },
    host,
  );
  try {
    const started = await session.startTurn([{ inputId: "in-1", text: "hi", attachments: [] }], settings);
    assert.equal(started.status, "accepted");
    const added = fake.calls
      .filter((call) => call.method === "mcp.add")
      .map((call) => (call.input as { server: string }).server);
    assert.deepEqual(added, ["valid_fs_goat", "linear_goat", perThreadGoat]);
  } finally {
    await session.shutdown();
  }
});
