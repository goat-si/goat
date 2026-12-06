import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

import { createServer } from "../src/server.ts";
import { engineLoaders } from "../src/engines.ts";
import type { EngineSession } from "../src/engine.ts";

function harness(engines = engineLoaders) {
  const lines: Array<Record<string, unknown>> = [];
  const exits: number[] = [];
  const server = createServer({
    engines,
    write: (line, done) => {
      lines.push(JSON.parse(line));
      done?.();
    },
    exit: (code) => exits.push(code),
    now: () => "2026-11-28T00:00:00.000Z",
  });
  const waitFor = async (predicate: (line: Record<string, unknown>) => boolean) => {
    for (let i = 0; i < 200; i += 1) {
      const found = lines.find(predicate);
      if (found !== undefined) return found;
      await new Promise((resolve) => setTimeout(resolve, 5));
    }
    throw new Error(`timed out; saw ${JSON.stringify(lines)}`);
  };
  return { server, lines, exits, waitFor };
}

const init = {
  protocol: 1,
  engine: "fake",
  threadId: "t1",
  cwd: "/tmp",
  resume: null,
  modelSelection: { instanceId: "fake", model: "m" },
  runtimeMode: "full-access",
  mcp: null,
  instructions: null,
  launch: null,
};

test("initialize, echo turn, shutdown", async () => {
  const h = harness();
  h.server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: init }));
  assert.deepEqual((await h.waitFor((l) => l.id === 1)).result, { engineRef: "fake-t1" });
  h.server.handleLine(
    JSON.stringify({
      id: 2,
      method: "turn.start",
      params: { inputs: [{ inputId: "i1", text: "hi", attachments: [] }], settings: init },
    }),
  );
  assert.deepEqual((await h.waitFor((l) => l.id === 2)).result, { status: "accepted", turnId: "turn-1" });
  const finished = await h.waitFor((l) => (l.event as { type?: string } | undefined)?.type === "turn_finished");
  assert.deepEqual(finished.event, { type: "turn_finished", turnId: "turn-1", outcome: { type: "done" } });
  const completed = h.lines.find((l) => (l.event as { type?: string } | undefined)?.type === "item_completed");
  assert.equal((completed?.event as { item: { text: string } }).item.text, "echo: hi");
  h.server.handleLine(JSON.stringify({ id: 3, method: "shutdown" }));
  await h.waitFor((l) => l.id === 3);
  assert.deepEqual(h.exits, [0]);
});

test("requests before initialize and unknown methods are bad_request", async () => {
  const h = harness();
  h.server.handleLine(JSON.stringify({ id: 1, method: "turn.start", params: {} }));
  h.server.handleLine(JSON.stringify({ id: 2, method: "nope" }));
  h.server.handleLine("not json");
  assert.equal(((await h.waitFor((l) => l.id === 1)).error as { code: string }).code, "bad_request");
  assert.equal(((await h.waitFor((l) => l.id === 2)).error as { code: string }).code, "bad_request");
  assert.ok(h.lines.some((l) => l.log !== undefined));
});

test("an engine that fails to load answers unavailable", async () => {
  const h = harness({ ...engineLoaders, muse: async () => { throw new Error("SDK unavailable"); } });
  h.server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { ...init, engine: "muse" } }));
  assert.equal(((await h.waitFor((l) => l.id === 1)).error as { code: string }).code, "unavailable");
});

test("fail emits exited once and exits 1", async () => {
  const h = harness();
  h.server.fail("boom");
  h.server.fail("again");
  assert.deepEqual(h.lines, [{ event: { type: "exited", reason: "boom" } }]);
  assert.deepEqual(h.exits, [1]);
});

test("initialize validates and forwards skills payload to the engine", async () => {
  const skills = {
    skillDirs: ["/tmp/builtin-skills", "/tmp/extra-skills"],
    builtInSkills: ["screen-code", "browser"],
    screenCodeSkillPath: "/tmp/builtin-skills/screen-code/SKILL.md",
    browserSkillPath: "/tmp/builtin-skills/browser/SKILL.md",
    computerUseSkillPath: null,
  };
  const h = harness();
  h.server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { ...init, skills } }));
  assert.deepEqual((await h.waitFor((l) => l.id === 1)).result, { engineRef: "fake-t1" });
  h.server.handleLine(
    JSON.stringify({
      id: 2,
      method: "turn.start",
      params: { inputs: [{ inputId: "i1", text: "inspect-skills", attachments: [] }], settings: init },
    }),
  );
  assert.deepEqual((await h.waitFor((l) => l.id === 2)).result, { status: "accepted", turnId: "turn-1" });
  await h.waitFor((l) => (l.event as { type?: string } | undefined)?.type === "turn_finished");
  const completed = h.lines.find((l) => (l.event as { type?: string } | undefined)?.type === "item_completed");
  assert.equal((completed?.event as { item: { text: string } }).item.text, `skills: ${JSON.stringify(skills)}`);
  h.server.handleLine(JSON.stringify({ id: 3, method: "shutdown" }));
  await h.waitFor((l) => l.id === 3);
});

test("initialize rejects malformed skills payloads with bad_request", async () => {
  for (const badSkills of [
    "not-an-object",
    ["/tmp/a"],
    { skillDirs: [123] },
    { builtInSkills: "screen-code" },
    { screenCodeSkillPath: 42 },
  ]) {
    const h = harness();
    h.server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { ...init, skills: badSkills } }));
    const reply = await h.waitFor((l) => l.id === 1);
    assert.equal((reply.error as { code: string }).code, "bad_request");
  }
});

test("P1-5: server.fail redacts credentials in exited.reason and runs bounded session.shutdown before exit", async () => {
  let shutdownCalls = 0;
  const fakeSession: EngineSession = {
    engineRef: "stub-1",
    startTurn: async () => ({ status: "declined", reason: "stub" }),
    steer: async () => ({ status: "declined", reason: "stub" }),
    interrupt: async () => {},
    answerRequest: async () => {},
    withdrawMemory: async () => {},
    shutdown: async () => {
      shutdownCalls += 1;
      await new Promise((resolve) => setTimeout(resolve, 15));
    },
  };
  const mcpSecret = ["mcp", "bearer", "secret", "998877"].join("-");
  const bearerTok = ["tok", "synthetic", "1234567890"].join("_");
  const apiKey = ["sk", "synthetic", "0123456789abcdef"].join("-");
  const slackTok = ["xoxb", "111111", "222222", "SynthSlack99"].join("-");
  const h = harness({
    ...engineLoaders,
    fake: async () => ({ start: async () => fakeSession }),
  });
  h.server.handleLine(
    JSON.stringify({
      id: 1,
      method: "initialize",
      params: { ...init, mcp: { url: "http://127.0.0.1:9/mcp", bearerToken: mcpSecret } },
    }),
  );
  await h.waitFor((l) => l.id === 1);

  h.server.fail(`crash Authorization: Bearer ${bearerTok} key=${apiKey} slack=${slackTok} mcp=${mcpSecret}`);
  h.server.fail("duplicate fail ignored");

  const exited = await h.waitFor((l) => (l.event as { type?: string } | undefined)?.type === "exited");
  const reason = (exited.event as { reason: string }).reason;
  assert.equal(shutdownCalls, 1, "session.shutdown must run once before fail exits");
  assert.equal(reason.includes(bearerTok), false, `bearer leaked: ${reason}`);
  assert.equal(reason.includes(apiKey), false, `apiKey leaked: ${reason}`);
  assert.equal(reason.includes(slackTok), false, `slack token leaked: ${reason}`);
  assert.equal(reason.includes(mcpSecret), false, `mcp secret leaked: ${reason}`);
  assert.deepEqual(h.exits, [1]);
});

test("P1-5: main.ts handles SIGTERM cleanly and handles stdout EPIPE without recursing or hanging", async () => {
  const entry = fileURLToPath(new URL("../src/main.ts", import.meta.url));

  // 1) SIGTERM shuts down cleanly with exit code 0
  const sigChild = spawn(process.execPath, [entry], { stdio: ["pipe", "pipe", "pipe"] });
  try {
    let out = "";
    sigChild.stdout.setEncoding("utf8");
    sigChild.stdout.on("data", (chunk: string) => { out += chunk; });
    sigChild.stdin.write(`${JSON.stringify({ id: 1, method: "initialize", params: init })}\n`);
    for (let i = 0; i < 400 && !out.includes("\n"); i += 1) {
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
    assert.ok(out.includes("fake-t1"), `expected init reply, got ${out}`);
    const exitInfo = new Promise<{ code: number | null; signal: NodeJS.Signals | null }>((resolve) => {
      sigChild.once("exit", (code, signal) => resolve({ code, signal }));
    });
    sigChild.kill("SIGTERM");
    const result = await Promise.race([
      exitInfo,
      new Promise<never>((_, reject) => setTimeout(() => reject(new Error("SIGTERM timed out")), 4_000)),
    ]);
    assert.equal(result.code, 0, `expected clean exit code 0 on SIGTERM, got ${JSON.stringify(result)}`);
    assert.equal(result.signal, null);
  } finally {
    sigChild.kill("SIGKILL");
  }

  // 2) Broken stdout (EPIPE) exits cleanly without uncaughtException crash loop or hang
  const pipeChild = spawn(process.execPath, [entry], { stdio: ["pipe", "pipe", "pipe"] });
  try {
    let stderr = "";
    pipeChild.stderr.setEncoding("utf8");
    pipeChild.stderr.on("data", (chunk: string) => { stderr += chunk; });
    const exitInfo = new Promise<{ code: number | null; signal: NodeJS.Signals | null }>((resolve) => {
      pipeChild.once("exit", (code, signal) => resolve({ code, signal }));
    });
    // Close our read end of child's stdout, then trigger a response write on child's stdout.
    pipeChild.stdout.destroy();
    await new Promise((resolve) => setTimeout(resolve, 30));
    pipeChild.stdin.write(`${JSON.stringify({ id: 1, method: "initialize", params: init })}\n`);
    const result = await Promise.race([
      exitInfo,
      new Promise<never>((_, reject) => setTimeout(() => reject(new Error("EPIPE child hung")), 4_000)),
    ]);
    assert.equal(result.code, 0, `expected clean exit code 0 on stdout EPIPE, got ${JSON.stringify(result)} stderr=${stderr}`);
  } finally {
    pipeChild.kill("SIGKILL");
  }
});

test("P2-4: shutdown or close arriving during pending initialize shuts down the late-resolving session", async () => {
  for (const trigger of ["shutdown", "close"] as const) {
    let releaseStart!: (s: EngineSession) => void;
    let startReached!: () => void;
    const reached = new Promise<void>((resolve) => { startReached = resolve; });
    let shutdownCalls = 0;
    const lateSession: EngineSession = {
      engineRef: "late-1",
      startTurn: async () => ({ status: "declined", reason: "late" }),
      steer: async () => ({ status: "declined", reason: "late" }),
      interrupt: async () => {},
      answerRequest: async () => {},
      withdrawMemory: async () => {},
      shutdown: async () => { shutdownCalls += 1; },
    };
    const lines: Array<Record<string, unknown>> = [];
    const exits: number[] = [];
    const server = createServer({
      engines: {
        ...engineLoaders,
        fake: async () => ({
          start: () => {
            startReached();
            return new Promise<EngineSession>((resolve) => { releaseStart = resolve; });
          },
        }),
      },
      write: (line, done) => { lines.push(JSON.parse(line)); done?.(); },
      exit: (code) => exits.push(code),
      shutdownGraceMs: 40,
    });

    server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: init }));
    await reached;

    if (trigger === "shutdown") {
      server.handleLine(JSON.stringify({ id: 2, method: "shutdown" }));
      for (let i = 0; i < 100 && exits.length === 0; i += 1) {
        await new Promise((resolve) => setTimeout(resolve, 10));
      }
    } else {
      await server.close();
    }
    assert.deepEqual(exits, [0], `${trigger}: should exit 0 after grace`);

    // Now module.start finally resolves after shutdown/close already ended the server.
    releaseStart(lateSession);
    for (let i = 0; i < 50 && shutdownCalls === 0; i += 1) {
      await new Promise((resolve) => setTimeout(resolve, 5));
    }
    assert.equal(shutdownCalls, 1, `${trigger}: late-resolving session must be shut down immediately`);
  }
});

test("P2-4: main.ts caps stdin line buffer at 80 MiB and drops oversized lines safely", async () => {
  const entry = fileURLToPath(new URL("../src/main.ts", import.meta.url));
  const child = spawn(process.execPath, [entry], { stdio: ["pipe", "pipe", "pipe"] });
  try {
    let out = "";
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (chunk: string) => { out += chunk; });
    const chunk1MiB = "a".repeat(1024 * 1024);
    for (let i = 0; i < 82; i += 1) {
      if (!child.stdin.write(chunk1MiB)) {
        await new Promise<void>((resolve) => child.stdin.once("drain", resolve));
      }
    }
    child.stdin.write("\n");
    child.stdin.write(`${JSON.stringify({ id: 9, method: "initialize", params: init })}\n`);
    for (let i = 0; i < 500; i += 1) {
      const parsed = out.trim().split("\n").filter(Boolean).map((l) => JSON.parse(l) as Record<string, unknown>);
      if (parsed.some((l) => l.id === 9)) {
        assert.ok(
          parsed.some((l) => typeof (l.log as { message?: string } | undefined)?.message === "string" && ((l.log as { message: string }).message).includes("oversized")),
          `expected oversized line warning log, got ${out}`,
        );
        return;
      }
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
    assert.fail(`timed out waiting for reply after oversized line; saw ${out.slice(0, 500)}`);
  } finally {
    child.stdin.end();
    child.kill("SIGKILL");
  }
});
