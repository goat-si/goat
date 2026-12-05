import { expect, test } from "@playwright/test";
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, readFileSync, rmSync, unlinkSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";
import { createInterface } from "node:readline";

const repo = resolve(process.cwd(), "../..");
const scratchRoot = resolve(homedir(), ".cache/goat2/scratch/pc_1535/compact-availability");
const webOrigin = `http://127.0.0.1:${Number(process.env.GOAT2_WEB_PORT ?? 5738)}`;
const token = "compact-isolated-test-token";
type Frame = { type?: string; reqId?: string; subId?: string; threadId?: string; ok?: boolean; line?: { type: string; text?: string; inputId?: string; cancelled?: boolean }; value?: { threadId?: string }; card?: { id: string; cardSeq: number; status: string; latestRunOutcome?: string; forkedFrom?: { threadId: string } } };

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

async function openContextPopover(page: import("@playwright/test").Page) {
  const ring = page.locator("[data-context-usage-ring] button");
  const popover = page.locator("[data-context-usage-popover]");
  await expect(async () => {
    await ring.hover();
    await ring.focus();
    await ring.click();
    await expect(popover).toBeVisible({ timeout: 2000 });
    await expect(popover.locator("[data-context-compact-button]")).toBeVisible({ timeout: 2000 });
  }).toPass({ timeout: 20_000 });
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

test("compact availability tracks real host history and queues behind an active turn", async ({ page }) => {
  test.setTimeout(180_000);
  const hostBin = resolve(repo, "target/debug/goat2-host");
  if (!existsSync(hostBin)) throw new Error("Build goat2-host before this test");
  // A lane must not start a second GOAT 2 host alongside one already on this machine.
  const existing = spawnSync("pgrep", ["-x", "goat2-host"], { stdio: "ignore" });
  if (existing.status !== 1) throw new Error("A goat2-host is already running or its status could not be checked");
  rmSync(scratchRoot, { recursive: true, force: true });
  mkdirSync(scratchRoot, { recursive: true });
  const recordPath = resolve(scratchRoot, "codex.jsonl");
  const release = resolve(scratchRoot, "release");
  const nativeHold = resolve(scratchRoot, "native-hold");
  const nativeRelease = resolve(scratchRoot, "native-release");
  const host = spawn(hostBin, [], {
    cwd: repo, detached: true, stdio: ["pipe", "pipe", "ignore"],
    env: { ...process.env, GOAT2_DATA_DIR: resolve(scratchRoot, "data"), GOAT2_HOST_PORT: "0", GOAT2_HOST_TOKEN: token,
      GOAT2_ENGINE: "codex", GOAT2_CODEX_BIN: resolve(repo, "apps/web/e2e/compact-availability.fake-codex.cjs"),
      GOAT2_DEV_ALLOWED_ORIGINS: webOrigin, COMPACT_RELEASE: release, COMPACT_NATIVE_HOLD: nativeHold, COMPACT_NATIVE_RELEASE: nativeRelease,
      DF3_CODEX_RECORD: recordPath, DF3_CODEX_TEMPLATE: resolve(repo, "crates/goat2-engine-codex/tests/fixtures/codex-0.167.0/basic.json") },
  });
  let socket: WebSocket | undefined;
  try {
    const url = await hostReady(host);
    socket = new WebSocket(`${url}?token=${encodeURIComponent(token)}`);
    await once(socket, "open");
    const wire = new Wire(socket);
    wire.send({ type: "subscribe_cards", subId: "compact-cards", after: null });
    await wire.take((frame) => frame.type === "cards_caught_up" && frame.subId === "compact-cards");
    const browserCommands: string[] = [];
    page.on("websocket", (ws) => ws.on("framesent", (frame) => {
      if (typeof frame.payload === "string") {
        const value = JSON.parse(frame.payload) as { type?: string };
        if (value.type) browserCommands.push(value.type);
      }
    }));
    await page.goto(`/?host=${encodeURIComponent(url)}&token=${encodeURIComponent(token)}`);
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    const input = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
    await input.fill("/compact");
    await input.press("Enter");
    await expect(page.getByRole("alert")).toContainText("Start the thread first");
    await expect(input).toHaveText("/compact");
    await expect(page.locator('[data-composer-item-id$=":compact"]')).toHaveCount(0);
    await openContextPopover(page);
    await expect(page.locator("[data-context-compact-button]")).toBeDisabled();
    await expect(page.locator("[data-context-usage-popover]")).toContainText("Start the thread first");
    expect(browserCommands).not.toContain("start_thread");
    expect(browserCommands).not.toContain("send_input");
    writeFileSync(nativeHold, "hold\n");
    const emptyStarted = await wire.command({ type: "start_thread", reqId: "empty-start", clientRequestId: "empty-start", kind: "user", title: "COMPACT_EMPTY", cwd: scratchRoot,
      modelSelection: { instanceId: "codex", model: "gpt-6-luna" }, runtimeMode: "full-access", text: "/compact" });
    const emptyId = emptyStarted.value?.threadId;
    if (!emptyId) throw new Error("Host did not return empty thread id");
    await expect.poll(() => existsSync(recordPath) && readFileSync(recordPath, "utf8").includes('"method":"native-held"'), { timeout: 10_000 }).toBe(true);
    wire.send({ type: "subscribe_thread", subId: "empty-thread", threadId: emptyId, after: null });
    await wire.take((frame) => frame.type === "thread_caught_up" && frame.subId === "empty-thread");
    await wire.command({ type: "send_input", reqId: "empty-queued", clientRequestId: "empty-queued", threadId: emptyId, text: "cancelled question", mode: "followup" });
    const emptyQueued = await wire.take((frame) => frame.type === "thread_event" && frame.subId === "empty-thread" && frame.line?.type === "input.accepted" && frame.line.text === "cancelled question");
    const emptyInputId = emptyQueued.line?.inputId;
    if (!emptyInputId) throw new Error("Queued input omitted its id");
    await wire.command({ type: "cancel_queued", reqId: "empty-cancel", clientRequestId: "empty-cancel", threadId: emptyId, inputId: emptyInputId });
    await wire.take((frame) => frame.type === "thread_event" && frame.subId === "empty-thread" && frame.line?.type === "input.changed" && frame.line.inputId === emptyInputId && frame.line.cancelled === true);
    await page.getByText("COMPACT_EMPTY", { exact: true }).first().click();
    await input.fill("/comp");
    await expect(page.locator('[data-composer-item-id$=":compact"]')).toHaveCount(0);
    await openContextPopover(page);
    await expect(page.locator("[data-context-compact-button]")).toBeDisabled();
    await expect(page.locator("[data-context-usage-popover]")).toContainText("Start the thread first");
    unlinkSync(nativeHold);
    writeFileSync(nativeRelease, "release\n");
    await wire.take((frame) => frame.type === "card_changed" && frame.card?.id === emptyId && frame.card.status === "idle" && frame.card.latestRunOutcome === "completed");
    const started = await wire.command({ type: "start_thread", reqId: "start", clientRequestId: "start", kind: "user", title: "COMPACT_PROOF", cwd: scratchRoot,
      modelSelection: { instanceId: "codex", model: "gpt-6-luna" }, runtimeMode: "full-access", text: "DF3_FIRST_QUESTION" });
    const threadId = started.value?.threadId;
    if (!threadId) throw new Error("Host did not return thread id");
    await expect.poll(() => existsSync(recordPath) && readFileSync(recordPath, "utf8").includes('"method":"ready"'), { timeout: 10_000 }).toBe(true);
    await wire.take((frame) => frame.type === "card_changed" && frame.card?.id === threadId && frame.card.status === "idle" && frame.card.latestRunOutcome === "completed");
    wire.send({ type: "subscribe_thread", subId: "compact-thread", threadId, after: null });
    await wire.take((frame) => frame.type === "thread_caught_up" && frame.subId === "compact-thread");
    const firstInput = await wire.take((frame) => frame.type === "thread_event" && frame.subId === "compact-thread" && frame.line?.type === "input.accepted" && frame.line.text === "DF3_FIRST_QUESTION");
    writeFileSync(resolve(scratchRoot, "recorded-input.json"), JSON.stringify(firstInput.line, null, 2) + "\n");
    await page.getByText("COMPACT_PROOF", { exact: true }).first().click();
    await expect(page.getByText("DF3_FIRST_ANSWER", { exact: true })).toBeVisible();
    await input.fill("/comp");
    await expect(page.locator('[data-composer-item-id$=":compact"]')).toBeVisible();
    await openContextPopover(page);
    await expect(page.locator("[data-context-compact-button]")).toBeEnabled();
    await wire.command({ type: "send_input", reqId: "hold", clientRequestId: "hold", threadId, text: "COMPACT_HOLD", mode: "followup" });
    await expect.poll(() => readFileSync(recordPath, "utf8").includes('"method":"held"'), { timeout: 10_000 }).toBe(true);
    await wire.command({ type: "send_input", reqId: "queued", clientRequestId: "queued", threadId, text: "temporary", mode: "followup" });
    const queued = await wire.take((frame) => frame.type === "thread_event" && frame.line?.type === "input.accepted" && frame.line.text === "temporary");
    const inputId = queued.line?.inputId;
    if (!inputId) throw new Error("Queued input omitted its id");
    await wire.command({ type: "edit_queued", reqId: "edit", clientRequestId: "edit", threadId, inputId, text: "/compact" });
    await wire.take((frame) => frame.type === "thread_event" && frame.line?.type === "input.changed" && frame.line.inputId === inputId && frame.line.text === "/compact");
    await wire.command({ type: "cancel_queued", reqId: "cancel", clientRequestId: "cancel", threadId, inputId });
    await wire.take((frame) => frame.type === "thread_event" && frame.line?.type === "input.changed" && frame.line.inputId === inputId && frame.line.cancelled === true);
    await expect(page.locator('[data-composer-item-id$=":compact"]')).toBeVisible();
    await expect(page.locator("[data-context-compact-button]")).toBeEnabled();
    await page.locator('[data-composer-item-id$=":compact"]').click();
    await input.press("Enter");
    await wire.take((frame) => frame.type === "thread_event" && frame.subId === "compact-thread" && frame.line?.type === "input.accepted" && frame.line.text === "/compact");
    await openContextPopover(page);
    await page.locator("[data-context-compact-button]").click();
    const accepted = await wire.take((frame) => frame.type === "thread_event" && frame.subId === "compact-thread" && frame.line?.type === "input.accepted" && frame.line.text === "/compact");
    expect(accepted.line?.type).toBe("input.accepted");
    expect(readFileSync(recordPath, "utf8").split("\n").filter((line) => line.includes('"method":"thread/compact/start"')).length).toBe(1);
    writeFileSync(release, "release\n");
    await expect.poll(() => readFileSync(recordPath, "utf8").split("\n").filter((line) => line.includes('"method":"thread/compact/start"')).length, { timeout: 20_000 }).toBe(3);
  } finally {
    socket?.close();
    await stopHost(host, recordPath);
  }
});
