import assert from "node:assert/strict";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { opencodeEngine } from "../src/engines/opencode/index.ts";
import { OpenCode2Session } from "../src/engines/opencode2/session.ts";
import type { EngineEvent, InitializeParams, TurnSettings } from "../src/protocol.ts";
import * as fakeV1 from "./fakes/opencode-sdk.ts";
import { scriptedRuntime } from "./fakes/opencode2-session.ts";

process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE = fileURLToPath(new URL("./fakes/opencode-sdk.ts", import.meta.url));

const modelSelection = { instanceId: "opencode", model: "test/model" };
const settings: TurnSettings = { modelSelection, runtimeMode: "full-access" };
const baseParams: InitializeParams = {
  protocol: 1,
  engine: "opencode",
  threadId: "thread-w10",
  cwd: "/tmp",
  resume: null,
  modelSelection,
  runtimeMode: "full-access",
  mcp: null,
  instructions: null,
  launch: null,
};
const tick = () => new Promise<void>((resolve) => setImmediate(resolve));
const input = (id: string, text: string) => [{ inputId: id, text, attachments: [] }];

function hostFor(events: EngineEvent[], logs: Array<{ level: string; message: string }> = [], failures: string[] = []) {
  return {
    emit(event: EngineEvent) { events.push(event); },
    log(level: string, message: string) { logs.push({ level, message }); },
    fail(reason: string) { failures.push(reason); },
    now: () => "2026-01-01T00:00:00Z",
  };
}

// ---------------------------------------------------------------------------
// P1-7: OpenCode 2 nativeSubagentLimit === 0
// ---------------------------------------------------------------------------

test("P1-7: OpenCode 2 enforces subagent deny on create, setConfig, permission grant update, and resume when nativeSubagentLimit === 0", async () => {
  const fake = scriptedRuntime();
  const events: EngineEvent[] = [];
  const session = await OpenCode2Session.fromRuntime(
    fake.runtime,
    { ...baseParams, runtimeMode: "full-access", nativeSubagentLimit: 0 },
    hostFor(events),
  );
  try {
    const createCall = fake.calls.find((c) => c.method === "session.create")?.input as {
      permissions: Array<{ action: string; resource: string; effect: string }>;
    };
    assert.deepEqual(
      createCall.permissions.at(-1),
      { action: "subagent", resource: "*", effect: "deny" },
      "session.create must end with subagent deny rule when nativeSubagentLimit === 0",
    );

    await session.setConfig({ modelSelection, runtimeMode: "approval-required" });
    const configUpdate = fake.calls.findLast((c) => c.method === "session.update")?.input as {
      permissions: Array<{ action: string; resource: string; effect: string }>;
    };
    assert.deepEqual(
      configUpdate.permissions.at(-1),
      { action: "subagent", resource: "*", effect: "deny" },
      "setConfig must retain subagent deny rule",
    );

    fake.emit("permission.asked", {
      id: "perm-shell",
      sessionID: session.engineRef,
      action: "shell",
      resources: ["*"],
      save: ["src/*"],
    });
    await tick();
    await session.answerRequest("perm-shell", { outcome: "acceptForSession" });
    const grantUpdate = fake.calls.findLast((c) => c.method === "session.update")?.input as {
      permissions: Array<{ action: string; resource: string; effect: string }>;
    };
    assert.deepEqual(
      grantUpdate.permissions.at(-1),
      { action: "subagent", resource: "*", effect: "deny" },
      "answerRequest session grant update must retain subagent deny rule",
    );
  } finally {
    await session.shutdown();
  }

  // Resume with nativeSubagentLimit: 0 must also apply subagent deny.
  const resumeFake = scriptedRuntime();
  const resumed = await OpenCode2Session.fromRuntime(
    resumeFake.runtime,
    { ...baseParams, resume: "session-v2", nativeSubagentLimit: 0 },
    hostFor([]),
  );
  try {
    const resumeUpdate = resumeFake.calls.find((c) => c.method === "session.update")?.input as {
      permissions: Array<{ action: string; resource: string; effect: string }>;
    };
    assert.deepEqual(
      resumeUpdate.permissions.at(-1),
      { action: "subagent", resource: "*", effect: "deny" },
      "resumed session.update must enforce subagent deny when nativeSubagentLimit === 0",
    );
  } finally {
    await resumed.shutdown();
  }

  // Positive / null / undefined nativeSubagentLimit must NOT insert subagent deny.
  for (const limit of [undefined, null, 2] as const) {
    const allowedFake = scriptedRuntime();
    const allowed = await OpenCode2Session.fromRuntime(
      allowedFake.runtime,
      { ...baseParams, ...(limit === undefined ? {} : { nativeSubagentLimit: limit }) },
      hostFor([]),
    );
    try {
      const createCall = allowedFake.calls.find((c) => c.method === "session.create")?.input as {
        permissions: Array<{ action: string; resource: string; effect: string }>;
      };
      assert.equal(
        createCall.permissions.some((r) => r.action === "subagent" && r.effect === "deny"),
        false,
        `nativeSubagentLimit=${String(limit)} must not deny subagents`,
      );
    } finally {
      await allowed.shutdown();
    }
  }
});

// ---------------------------------------------------------------------------
// P1-7: OpenCode 1.x nativeSubagentLimit === 0
// ---------------------------------------------------------------------------

test("P1-7: OpenCode 1.x enforces task deny on create, resume, setConfig, and children when nativeSubagentLimit === 0", async () => {
  const taskDeny = { permission: "task", pattern: "*", action: "deny" };

  // 1. Fresh session with nativeSubagentLimit: 0
  fakeV1.reset();
  const session = await opencodeEngine.start(
    { ...baseParams, cwd: process.cwd(), nativeSubagentLimit: 0 },
    hostFor([]),
  );
  try {
    const created = fakeV1.calls.find((c) => c.method === "create")?.args as {
      permission: Array<{ permission: string; pattern: string; action: string }>;
      metadata?: { goatPermissionBase?: unknown[]; goatSubagentDeny?: unknown };
    };
    assert.deepEqual(created.permission.at(-1), taskDeny, "1.x create must append task deny rule");
    assert.equal(created.metadata?.goatSubagentDeny, true, "1.x create must record goatSubagentDeny: true");
    assert.equal(
      created.metadata?.goatPermissionBase?.length,
      created.permission.length - 1,
      "goatPermissionBase must not absorb the trailing task deny rule",
    );

    // setConfig preserves subagentsDenied for subsequent child sessions
    assert.ok(session.setConfig);
    await session.setConfig({ modelSelection, runtimeMode: "full-access" });
    await fakeV1.sendEvent("session.created", {
      info: { id: "child-after-config", parentID: session.engineRef, permission: [] },
    });
    const childUpdate = fakeV1.calls.find(
      (c) => c.method === "update" && (c.args as { sessionID?: string }).sessionID === "child-after-config",
    )?.args as { permission: unknown[]; metadata?: { goatSubagentDeny?: unknown } };
    assert.deepEqual(childUpdate.permission.at(-1), taskDeny, "1.x child must inherit task deny");
    assert.equal(childUpdate.metadata?.goatSubagentDeny, true);
  } finally {
    await session.shutdown();
  }

  // 2. Resumed session without prior task deny enforces it when nativeSubagentLimit === 0
  fakeV1.reset();
  const base = [
    { permission: "*", pattern: "*", action: "allow" as const },
    { permission: "external_directory", pattern: "*", action: "allow" as const },
  ];
  fakeV1.setNativePermission("session-fake", base);
  fakeV1.setNativeMetadata("session-fake", { goatPermissionBase: base, goatSubagentDeny: false });
  fakeV1.setChildren("session-fake", ["existing-child"]);
  const resumed = await opencodeEngine.start(
    { ...baseParams, cwd: process.cwd(), resume: "session-fake", nativeSubagentLimit: 0 },
    hostFor([]),
  );
  try {
    const rootUpdate = fakeV1.calls.find(
      (c) => c.method === "update" && (c.args as { sessionID?: string }).sessionID === "session-fake",
    )?.args as { permission: unknown[]; metadata?: { goatSubagentDeny?: unknown } };
    assert.ok(rootUpdate, "resumed root must be updated to add task deny");
    assert.deepEqual(rootUpdate.permission.at(-1), taskDeny);
    assert.equal(rootUpdate.metadata?.goatSubagentDeny, true);

    const childUpdate = fakeV1.calls.find(
      (c) => c.method === "update" && (c.args as { sessionID?: string }).sessionID === "existing-child",
    )?.args as { permission: unknown[]; metadata?: { goatSubagentDeny?: unknown } };
    assert.ok(childUpdate, "resumed child must inherit task deny");
    assert.deepEqual(childUpdate.permission.at(-1), taskDeny);
    assert.equal(childUpdate.metadata?.goatSubagentDeny, true);
  } finally {
    await resumed.shutdown();
  }

  // 3. Positive / null / undefined nativeSubagentLimit must NOT insert task deny
  for (const limit of [undefined, null, 3] as const) {
    fakeV1.reset();
    const allowed = await opencodeEngine.start(
      { ...baseParams, cwd: process.cwd(), ...(limit === undefined ? {} : { nativeSubagentLimit: limit }) },
      hostFor([]),
    );
    try {
      const created = fakeV1.calls.find((c) => c.method === "create")?.args as {
        permission: Array<{ permission: string; pattern: string; action: string }>;
        metadata?: { goatSubagentDeny?: unknown };
      };
      assert.equal(
        created.permission.some((r) => r.permission === "task" && r.action === "deny"),
        false,
        `1.x nativeSubagentLimit=${String(limit)} must not deny task`,
      );
      assert.equal(created.metadata?.goatSubagentDeny, false);
    } finally {
      await allowed.shutdown();
    }
  }
});

// ---------------------------------------------------------------------------
// P1-9: OpenCode2Session.shutdown() bounded pre-close HTTP cleanup
// ---------------------------------------------------------------------------

test("P1-9: OpenCode2Session.shutdown bounds hanging interrupt and MCP removals so closeRuntime runs well within 5s grace", async () => {
  const fake = scriptedRuntime();
  const events: EngineEvent[] = [];
  const logs: Array<{ level: string; message: string }> = [];
  const abortedSignals: AbortSignal[] = [];

  // Override client.session.interrupt and client.mcp.remove so they hang forever (even ignoring signal),
  // simulating a stuck opencode server during shutdown.
  const originalInterrupt = fake.runtime.client.session.interrupt.bind(fake.runtime.client.session);
  const never = () => new Promise<never>(() => {});
  let hangPreClose = false;
  (fake.runtime.client.session as { interrupt: unknown }).interrupt = (
    req: { sessionID: string },
    opts?: { signal?: AbortSignal },
  ) => {
    if (!hangPreClose) return originalInterrupt(req, opts);
    if (opts?.signal) abortedSignals.push(opts.signal);
    return never();
  };
  (fake.runtime.client.mcp as { remove: unknown }).remove = (
    _req: unknown,
    opts?: { signal?: AbortSignal },
  ) => {
    if (opts?.signal) abortedSignals.push(opts.signal);
    return never();
  };

  const session = await OpenCode2Session.fromRuntime(
    fake.runtime,
    {
      ...baseParams,
      mcp: { url: "http://127.0.0.1:4242/mcp", bearerToken: "synthetic-token" },
      externalMcpServers: [
        { name: "ext1", providerName: "ext1_goat", transport: "http", url: "https://ext1.invalid/mcp", headers: {} },
        { name: "ext2", providerName: "ext2_goat", transport: "http", url: "https://ext2.invalid/mcp", headers: {} },
      ],
    },
    hostFor(events, logs),
  );

  // Start a turn so `turn`, `mcpOwned`, AND 2 `externalMcpOwned` entries all need pre-close cleanup.
  const started = await session.startTurn(input("i1", "hold"), settings);
  assert.equal(started.status, "accepted");
  await tick();

  hangPreClose = true;
  const startMs = Date.now();
  await session.shutdown();
  const elapsedMs = Date.now() - startMs;

  assert.ok(
    fake.calls.some((c) => c.method === "close"),
    "closeRuntime() must still run when pre-close HTTP cleanup hangs",
  );
  assert.ok(
    elapsedMs < 2_800,
    `shutdown() took ${elapsedMs}ms; must leave >= 2.2s–3s margin inside server.ts's 5,000ms grace`,
  );
  assert.equal(abortedSignals.length, 4, "interrupt + goat mcp.remove + 2 external mcp.remove must all run under shared signal");
  assert.ok(
    abortedSignals.every((sig) => sig.aborted),
    "shared pre-close deadline signal must be aborted for every hanging call",
  );
});

// ---------------------------------------------------------------------------
// P2-8: OpenCode2Session preserves formatted.nonCacheable on this.requests
// ---------------------------------------------------------------------------

test("P2-8: OpenCode2Session never caches grants for action='mcp' when tracked tool is a non-cacheable GOAT tool", async () => {
  const fake = scriptedRuntime();
  const events: EngineEvent[] = [];
  const goat = "goat-thread-w10";
  const session = await OpenCode2Session.fromRuntime(
    fake.runtime,
    {
      ...baseParams,
      runtimeMode: "approval-required",
      mcp: { url: "http://127.0.0.1:4242/mcp", bearerToken: "synthetic-token" },
    },
    hostFor(events),
  );
  try {
    const started = await session.startTurn(input("i1", "run tool"), {
      modelSelection,
      runtimeMode: "approval-required",
    });
    assert.equal(started.status, "accepted");
    await tick();

    for (const [idx, toolName, outcome] of [
      [1, `${goat}_goat_call`, "acceptForSession"],
      [2, `${goat}_goat_screen_run`, "acceptAlways"],
      [3, "goat.goat_run", "acceptForSession"],
      [4, "goat/goat_code_run", "acceptAlways"],
    ] as const) {
      const toolId = `tool-${idx}`;
      const permId = `perm-${idx}`;
      fake.emit("session.tool.input.started", {
        sessionID: session.engineRef,
        assistantMessageID: "m1",
        id: toolId,
        name: toolName,
      });
      fake.emit("permission.asked", {
        id: permId,
        sessionID: session.engineRef,
        action: "mcp",
        resources: ["*"],
        save: ["*"],
        source: { type: "tool", id: toolId, messageID: "m1" },
      });
      await tick();

      const updatesBefore = fake.calls.filter((c) => c.method === "session.update").length;
      await session.answerRequest(permId, { outcome });
      const updatesAfter = fake.calls.filter((c) => c.method === "session.update").length;
      assert.equal(
        updatesAfter,
        updatesBefore,
        `${toolName} with action='mcp' and outcome=${outcome} must never persist a session grant`,
      );
      const reply = fake.calls.findLast((c) => c.method === "permission.reply")?.input as {
        requestID: string;
        decision: string;
      };
      assert.equal(reply.requestID, permId);
      assert.equal(reply.decision, "once");
    }
  } finally {
    await session.shutdown();
  }
});
