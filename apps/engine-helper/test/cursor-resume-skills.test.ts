import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { makeCursorAgentOptions } from "../src/engines/cursor/options.ts";
import type { InitializeParams } from "../src/protocol.ts";

const entry = fileURLToPath(new URL("../src/main.ts", import.meta.url));
const fake = fileURLToPath(new URL("./fakes/cursor-sdk.ts", import.meta.url));
const init: InitializeParams = {
  protocol: 1,
  engine: "cursor",
  threadId: "t",
  cwd: "/tmp",
  resume: null,
  modelSelection: { instanceId: "cursor", model: "auto" },
  runtimeMode: "full-access",
  mcp: { url: "http://127.0.0.1:9/mcp", bearerToken: "fake-mcp" },
  instructions: null,
  launch: null,
};
const settings = { modelSelection: init.modelSelection, runtimeMode: init.runtimeMode };

interface HelperLine {
  readonly id?: number;
  readonly result?: Record<string, unknown>;
  readonly event?: { readonly type?: string; readonly turnId?: string };
}

function helper(env: Record<string, string> = {}) {
  const child = spawn(process.execPath, [entry], {
    env: {
      PATH: process.env.PATH,
      HOME: "/nonexistent",
      GOAT2_ENGINE_HELPER_SDK_CURSOR: fake,
      CURSOR_API_KEY: "fake-key",
      CURSOR_BACKEND_URL: "http://127.0.0.1:9",
      ...env,
    },
    stdio: ["pipe", "pipe", "pipe"],
  });
  const lines: HelperLine[] = [];
  const waiters: Array<() => void> = [];
  createInterface({ input: child.stdout }).on("line", (line) => {
    lines.push(JSON.parse(line) as HelperLine);
    for (const w of waiters.splice(0)) w();
  });
  const waitFor = async (predicate: (line: HelperLine) => boolean): Promise<HelperLine> => {
    for (;;) {
      const found = lines.find(predicate);
      if (found) return found;
      await new Promise<void>((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error(`timeout: ${JSON.stringify(lines)}`)), 3000);
        waiters.push(() => {
          clearTimeout(timer);
          resolve();
        });
      });
    }
  };
  let next = 0;
  const request = async (method: string, params: unknown) => {
    const id = ++next;
    child.stdin.write(JSON.stringify({ id, method, params }) + "\n");
    return waitFor((l) => l.id === id);
  };
  return { child, waitFor, request };
}

const input = (text: string) => [{ inputId: "i", text, attachments: [] }];

test("Cursor resumed session preserves appendSystemPrompt once, omits firstMessagePreamble, and fresh session sends both once", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-cursor-preamble-"));
  const instructions = {
    appendSystemPrompt: "<goat_memory>remember this</goat_memory>\n<code_mode>enabled</code_mode>\nMCP: use goat_call",
    firstMessagePreamble: "FRESH_SESSION_ONLY_PREAMBLE",
  };
  const readSent = async (logPath: string) =>
    (await readFile(logPath, "utf8"))
      .split("\n")
      .filter(Boolean)
      .map((line) => JSON.parse(line) as string);
  try {
    // 1. Fresh session: turn 1 gets appendSystemPrompt + firstMessagePreamble; turn 2 gets neither.
    const freshLog = join(dir, "fresh.log");
    const hFresh = helper({ GOAT_TEST_SENT_LOG: freshLog });
    try {
      await hFresh.request("initialize", { ...init, resume: null, instructions });
      const t1 = (await hFresh.request("turn.start", { inputs: input("fresh turn 1"), settings })).result;
      assert.equal(t1?.status, "accepted");
      await hFresh.waitFor((l) => l.event?.type === "turn_finished" && l.event.turnId === t1?.turnId);
      const t2 = (await hFresh.request("turn.start", { inputs: input("fresh turn 2"), settings })).result;
      assert.equal(t2?.status, "accepted");
      await hFresh.waitFor((l) => l.event?.type === "turn_finished" && l.event.turnId === t2?.turnId);
      await hFresh.request("shutdown", {});
    } finally {
      hFresh.child.kill();
    }
    const freshSent = await readSent(freshLog);
    assert.deepEqual(freshSent, [
      `${instructions.appendSystemPrompt}\n\n${instructions.firstMessagePreamble}\n\nfresh turn 1`,
      "fresh turn 2",
    ]);

    // 2. Resumed session: turn 1 preserves appendSystemPrompt (omitting firstMessagePreamble); turn 2 clears it.
    const resumedLog = join(dir, "resumed.log");
    const hResumed = helper({ GOAT_TEST_SENT_LOG: resumedLog });
    try {
      await hResumed.request("initialize", { ...init, resume: "existing-agent-id", instructions });
      const t1 = (await hResumed.request("turn.start", { inputs: input("resumed turn 1"), settings })).result;
      assert.equal(t1?.status, "accepted");
      await hResumed.waitFor((l) => l.event?.type === "turn_finished" && l.event.turnId === t1?.turnId);
      const t2 = (await hResumed.request("turn.start", { inputs: input("resumed turn 2"), settings })).result;
      assert.equal(t2?.status, "accepted");
      await hResumed.waitFor((l) => l.event?.type === "turn_finished" && l.event.turnId === t2?.turnId);
      await hResumed.request("shutdown", {});
    } finally {
      hResumed.child.kill();
    }
    const resumedSent = await readSent(resumedLog);
    assert.deepEqual(resumedSent, [
      `${instructions.appendSystemPrompt}\n\nresumed turn 1`,
      "resumed turn 2",
    ]);
    assert.equal(resumedSent[0]?.includes("FRESH_SESSION_ONLY_PREAMBLE"), false);

    // 3. Resumed session with failed first send keeps preamble until a turn is actually admitted.
    const retryLog = join(dir, "retry.log");
    const hRetry = helper({ GOAT_TEST_SENT_LOG: retryLog });
    try {
      await hRetry.request("initialize", { ...init, resume: "existing-agent-id", instructions });
      // Empty text is declined before send -> must not consume preamble.
      const declined = (await hRetry.request("turn.start", { inputs: input("   "), settings })).result;
      assert.equal(declined?.status, "declined");
      // First real send succeeds with appendSystemPrompt intact, then turn 2 omits it.
      const t1 = (await hRetry.request("turn.start", { inputs: input("after decline"), settings })).result;
      assert.equal(t1?.status, "accepted");
      await hRetry.waitFor((l) => l.event?.type === "turn_finished" && l.event.turnId === t1?.turnId);
      const t2 = (await hRetry.request("turn.start", { inputs: input("turn two"), settings })).result;
      assert.equal(t2?.status, "accepted");
      await hRetry.waitFor((l) => l.event?.type === "turn_finished" && l.event.turnId === t2?.turnId);
      await hRetry.request("shutdown", {});
    } finally {
      hRetry.child.kill();
    }
    assert.deepEqual(await readSent(retryLog), [
      `${instructions.appendSystemPrompt}\n\nafter decline`,
      "turn two",
    ]);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("Cursor does not forward skills.skillDirs into local.dirs on create or resume (keeps write scope confined to cwd)", async () => {
  const withoutSkills = makeCursorAgentOptions(init, "api-key");
  assert.equal("dirs" in (withoutSkills.local ?? {}), false);

  const skillsPayload = {
    skillDirs: ["/tmp", "/opt/builtin-skills/screen-code", "/opt/extra-skills"],
    builtInSkills: ["screen-code"],
    screenCodeSkillPath: "/opt/builtin-skills/screen-code/SKILL.md",
  };
  const withSkills = makeCursorAgentOptions({ ...init, skills: skillsPayload }, "api-key");
  assert.equal("dirs" in (withSkills.local ?? {}), false);

  const hCreate = helper({ GOAT_TEST_FORBID_LOCAL_DIRS: "1" });
  try {
    const initialized = await hCreate.request("initialize", { ...init, skills: skillsPayload });
    assert.equal(initialized.result?.engineRef, "cursor-new");
    await hCreate.request("shutdown", {});
  } finally {
    hCreate.child.kill();
  }

  const hResume = helper({ GOAT_TEST_FORBID_LOCAL_DIRS: "1" });
  try {
    const initialized = await hResume.request("initialize", { ...init, resume: "existing-agent", skills: skillsPayload });
    assert.equal(initialized.result?.engineRef, "existing-agent");
    await hResume.request("shutdown", {});
  } finally {
    hResume.child.kill();
  }
});
