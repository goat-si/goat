import { expect, test } from "@playwright/test";
import { spawn, type ChildProcess } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";
import { createInterface } from "node:readline";

const repo = resolve(process.cwd(), "../..");
const scratchRoot = resolve(homedir(), ".cache/goat2/scratch/df3/fork-history");
const webOrigin = `http://127.0.0.1:${Number(process.env.GOAT2_WEB_PORT ?? 5734)}`;
const token = "df3-isolated-test-token";
type Frame = { type?: string; reqId?: string; subId?: string; threadId?: string; ok?: boolean; line?: { type: string }; value?: { threadId?: string }; card?: { id: string; cardSeq: number; status: string; latestRunOutcome?: string; forkedFrom?: { threadId: string } } };

class Wire {
  private readonly frames: Frame[] = [];
  private wake: (() => void) | null = null;
  constructor(readonly socket: WebSocket) {
    socket.addEventListener("message", (event) => { this.frames.push(JSON.parse(String(event.data))); this.wake?.(); });
  }
  send(frame: object) { this.socket.send(JSON.stringify(frame)); }
  async take(predicate: (frame: Frame) => boolean, timeoutMs = 20_000): Promise<Frame> {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const index = this.frames.findIndex(predicate);
      if (index >= 0) return this.frames.splice(index, 1)[0]!;
      const remaining = deadline - Date.now();
      if (remaining <= 0) throw new Error("Timed out waiting for host frame");
      await new Promise<void>((resolveWait) => {
        const timer = setTimeout(() => { this.wake = null; resolveWait(); }, remaining);
        this.wake = () => { clearTimeout(timer); this.wake = null; resolveWait(); };
      });
    }
  }
  async command(frame: { reqId: string } & Record<string, unknown>) {
    this.send(frame);
    const result = await this.take((value) => value.type === "command_result" && value.reqId === frame.reqId);
    if (!result.ok) throw new Error(`Host rejected ${String(frame.type)} request`);
    return result;
  }
}

async function hostReady(child: ChildProcess): Promise<string> {
  if (!child.stdout) throw new Error("Host stdout unavailable");
  const lines = createInterface({ input: child.stdout });
  try {
    const [line] = await Promise.race([
      once(lines, "line") as Promise<[string]>,
      once(child, "exit").then(() => { throw new Error("Host exited before readiness"); }),
      new Promise<never>((_, reject) => setTimeout(() => reject(new Error("Host readiness timed out")), 10_000)),
    ]);
    const ready = JSON.parse(line) as { wsUrl?: string };
    if (!ready.wsUrl) throw new Error("Host readiness omitted wsUrl");
    return ready.wsUrl;
  } finally { lines.close(); child.stdout.resume(); }
}

async function stopHost(child: ChildProcess, recordPath: string) {
  const exited = child.exitCode !== null || child.signalCode !== null ? Promise.resolve() : once(child, "exit").then(() => {});
  child.stdin?.end();
  const graceful = await Promise.race([exited.then(() => true), new Promise<false>((resolveWait) => setTimeout(() => resolveWait(false), 5000))]);
  if (!graceful && child.pid) {
    try { process.kill(-child.pid, "SIGKILL"); } catch (error) { if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error; }
    await exited;
  }
  // The host owns its engine children; if it did not reap one, terminate only PIDs this fixture recorded.
  const records = existsSync(recordPath) ? readFileSync(recordPath, "utf8").trim().split("\n").filter(Boolean).map((line) => JSON.parse(line)) : [];
  const exitedPids = new Set(records.filter((record) => record.method === "exit").map((record) => record.pid));
  for (const record of records.filter((entry) => entry.method === "ready")) {
    if (!exitedPids.has(record.pid)) {
      try { process.kill(record.pid, "SIGKILL"); } catch (error) { if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error; }
    }
    const deadline = Date.now() + 5000;
    for (;;) {
      try { process.kill(record.pid, 0); } catch (error) {
        if ((error as NodeJS.ErrnoException).code === "ESRCH") break;
        throw error;
      }
      if (Date.now() >= deadline) throw new Error("Fake Codex process did not exit during teardown");
      await new Promise((resolveWait) => setTimeout(resolveWait, 25));
    }
  }
}

test("real host shows bounded fork history and injects portable context once", async ({ page }) => {
  test.setTimeout(180_000);
  let proofPassed = false;
  const hostBin = resolve(repo, "target/debug/goat2-host");
  if (!existsSync(hostBin)) throw new Error("Build target/debug/goat2-host before running this proof");
  mkdirSync(scratchRoot, { recursive: true });
  const scratch = resolve(scratchRoot, `run-${process.pid}`);
  rmSync(scratch, { recursive: true, force: true });
  mkdirSync(scratch);
  const recordPath = resolve(scratch, "codex.jsonl");
  const fake = resolve(repo, "apps/web/e2e/fork-history.fake-codex.cjs");
  const host = spawn(hostBin, [], {
    cwd: repo, detached: true, stdio: ["pipe", "pipe", "ignore"],
    env: { ...process.env, GOAT2_DATA_DIR: resolve(scratch, "data"), GOAT2_HOST_PORT: "0", GOAT2_HOST_TOKEN: token, GOAT2_ENGINE: "codex", GOAT2_CODEX_BIN: fake, GOAT2_DEV_ALLOWED_ORIGINS: webOrigin,
      DF3_CODEX_RECORD: recordPath, DF3_CODEX_TEMPLATE: resolve(repo, "crates/goat2-engine-codex/tests/fixtures/codex-0.167.0/basic.json") },
  });
  let socket: WebSocket | undefined;
  try {
    const url = await hostReady(host);
    socket = new WebSocket(`${url}?token=${encodeURIComponent(token)}`);
    await once(socket, "open");
    const wire = new Wire(socket);
    wire.send({ type: "subscribe_cards", subId: "df3-cards", after: null });
    await wire.take((frame) => frame.type === "cards_caught_up" && frame.subId === "df3-cards");
    const started = await wire.command({ type: "start_thread", reqId: "start", clientRequestId: "start", kind: "user", title: "DF3_SOURCE", cwd: scratch,
      modelSelection: { instanceId: "codex", model: "gpt-6-luna" }, runtimeMode: "full-access", text: "DF3_FIRST_QUESTION" });
    const sourceId = started.value?.threadId;
    if (!sourceId) throw new Error("Host did not return the source thread id");
    // The engine writes its ready record as soon as its child process starts; only then do turn deadlines apply.
    await expect.poll(() => existsSync(recordPath) && readFileSync(recordPath, "utf8").includes('"method":"ready"'), { timeout: 10_000 }).toBe(true);
    await wire.take((frame) => frame.type === "card_changed" && frame.card?.id === sourceId && frame.card.status === "idle" && frame.card.latestRunOutcome === "completed");
    wire.send({ type: "subscribe_thread", subId: "df3-source", threadId: sourceId, after: null });
    await wire.take((frame) => frame.type === "thread_caught_up" && frame.subId === "df3-source");
    await wire.command({ type: "send_input", reqId: "second", clientRequestId: "second", threadId: sourceId, text: "DF3_SECOND_QUESTION", mode: "followup" });
    await wire.take((frame) => frame.type === "thread_event" && frame.subId === "df3-source" && frame.line?.type === "run.finished");

    await page.goto(`/?host=${encodeURIComponent(url)}&token=${encodeURIComponent(token)}`);
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await page.getByText("DF3_SOURCE", { exact: true }).first().click();
    await expect(page.getByText("DF3_FIRST_ANSWER", { exact: true })).toBeVisible();
    await expect(page.getByText("DF3_SECOND_ANSWER", { exact: true })).toBeVisible();
    await page.getByRole("button", { name: "Fork from this response" }).first().click();
    const child = await wire.take((frame) => frame.type === "card_changed" && frame.card?.forkedFrom?.threadId === sourceId);
    const childId = child.card!.id;
    const timeline = page.locator(`[data-timeline="${childId}"]`);
    // Fork completion has no client deadline; bound this proof's wait for navigation to this exact child.
    await expect(timeline).toBeVisible({ timeout: 125_000 });
    await expect(timeline).toContainText("DF3_FIRST_QUESTION");
    await expect(timeline).toContainText("DF3_FIRST_ANSWER");
    await expect(timeline).not.toContainText("DF3_SECOND_QUESTION");
    await expect(timeline).not.toContainText("DF3_SECOND_ANSWER");
    const input = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
    await input.fill("DF3_FOLLOWUP");
    await input.press("Enter");
    await expect(timeline).toContainText("DF3_CONTEXT_KEPT");
    await input.fill("DF3_NEXT");
    await input.press("Enter");
    await expect.poll(() => readFileSync(recordPath, "utf8").split("\n").filter((line) => line.includes('"method":"turn/start"')).length).toBe(4);
    const turns = readFileSync(recordPath, "utf8").trim().split("\n").map((line) => JSON.parse(line)).filter((entry) => entry.method === "turn/start");
    const followup = turns.find((entry) => entry.text.includes("DF3_FOLLOWUP"));
    const next = turns.find((entry) => entry.text.includes("DF3_NEXT"));
    expect(followup.text.match(/DF3_FIRST_QUESTION/g)).toHaveLength(1);
    expect(followup.text.match(/DF3_FIRST_ANSWER/g)).toHaveLength(1);
    expect(followup.text).not.toContain("DF3_SECOND_QUESTION");
    expect(followup.text).not.toContain("DF3_SECOND_ANSWER");
    expect(followup.text.trim().endsWith("DF3_FOLLOWUP")).toBe(true);
    expect(next.text).not.toContain("DF3_FIRST_QUESTION");
    proofPassed = true;
  } finally {
    socket?.close();
    try { await stopHost(host, recordPath); }
    finally {
      if (proofPassed) rmSync(scratch, { recursive: true, force: true });
      else console.log("retained failure scratch:", scratch);
    }
  }
});
