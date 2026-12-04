import { expect, test } from "@playwright/test";
import { spawn, type ChildProcess } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";
import { createInterface } from "node:readline";

const repo = resolve(process.cwd(), "../..");
const scratchRoot = resolve(homedir(), ".cache/goat2/scratch/n8/preview-live-frames");
const webOrigin = `http://127.0.0.1:${Number(process.env.GOAT2_WEB_PORT ?? 5738)}`;
const token = "n8-live-frames-test-token";

type Frame = {
  type?: string;
  reqId?: string;
  subId?: string;
  ok?: boolean;
  value?: { threadId?: string };
  event?: { type?: string; seq?: number; mime?: string; data?: string; reason?: string };
};

class Wire {
  private readonly frames: Frame[] = [];
  private wake: (() => void) | null = null;
  constructor(readonly socket: WebSocket) {
    socket.addEventListener("message", (event) => {
      this.frames.push(JSON.parse(String(event.data)));
      this.wake?.();
    });
  }
  send(frame: object) {
    this.socket.send(JSON.stringify(frame));
  }
  async take(predicate: (frame: Frame) => boolean, timeoutMs = 20_000): Promise<Frame> {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const index = this.frames.findIndex(predicate);
      if (index >= 0) return this.frames.splice(index, 1)[0]!;
      const remaining = deadline - Date.now();
      if (remaining <= 0) throw new Error("Timed out waiting for host frame");
      await new Promise<void>((resolveWait) => {
        const timer = setTimeout(() => {
          this.wake = null;
          resolveWait();
        }, remaining);
        this.wake = () => {
          clearTimeout(timer);
          this.wake = null;
          resolveWait();
        };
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
      once(child, "exit").then(() => {
        throw new Error("Host exited before readiness");
      }),
      new Promise<never>((_, reject) => setTimeout(() => reject(new Error("Host readiness timed out")), 10_000)),
    ]);
    const ready = JSON.parse(line) as { wsUrl?: string };
    if (!ready.wsUrl) throw new Error("Host readiness omitted wsUrl");
    return ready.wsUrl;
  } finally {
    lines.close();
    child.stdout.resume();
  }
}

async function stopHost(child: ChildProcess, recordPath: string) {
  const exited = child.exitCode !== null || child.signalCode !== null ? Promise.resolve() : once(child, "exit").then(() => {});
  child.stdin?.end();
  const graceful = await Promise.race([
    exited.then(() => true),
    new Promise<false>((resolveWait) => setTimeout(() => resolveWait(false), 5000)),
  ]);
  if (!graceful && child.pid) {
    try {
      process.kill(-child.pid, "SIGKILL");
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error;
    }
    await exited;
  }
  const records = existsSync(recordPath)
    ? readFileSync(recordPath, "utf8")
        .trim()
        .split("\n")
        .filter(Boolean)
        .map((line) => JSON.parse(line))
    : [];
  const exitedPids = new Set(records.filter((r) => r.method === "exit").map((r) => r.pid));
  for (const record of records.filter((entry) => entry.method === "ready")) {
    if (!exitedPids.has(record.pid)) {
      try {
        process.kill(record.pid, "SIGKILL");
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error;
      }
    }
  }
}

test("real goat2-host streams live updating JPEG frames into the Agents on screen card and pauses on Take over", async ({ page }) => {
  test.setTimeout(120_000);
  let proofPassed = false;
  const hostBin = resolve(repo, "target/debug/goat2-host");
  if (!existsSync(hostBin)) throw new Error("Build target/debug/goat2-host before running this proof");
  mkdirSync(scratchRoot, { recursive: true });
  const scratch = resolve(scratchRoot, `run-${process.pid}`);
  rmSync(scratch, { recursive: true, force: true });
  mkdirSync(scratch);
  const recordPath = resolve(scratch, "codex.jsonl");
  const fake = resolve(repo, "apps/web/e2e/preview-live-frames.fake-codex.cjs");

  const host = spawn(hostBin, [], {
    cwd: repo,
    detached: true,
    stdio: ["pipe", "pipe", "ignore"],
    env: {
      ...process.env,
      GOAT2_DATA_DIR: resolve(scratch, "data"),
      GOAT2_HOST_PORT: "0",
      GOAT2_HOST_TOKEN: token,
      GOAT2_ENGINE: "codex",
      GOAT2_CODEX_BIN: fake,
      GOAT2_DEV_ALLOWED_ORIGINS: webOrigin,
      GOAT2_TEST_FAKE_PREVIEW_FRAMES: "1",
      N8_CODEX_RECORD: recordPath,
      N8_CODEX_TEMPLATE: resolve(repo, "crates/goat2-engine-codex/tests/fixtures/codex-0.167.0/basic.json"),
    },
  });

  let socket: WebSocket | undefined;
  try {
    const url = await hostReady(host);
    socket = new WebSocket(`${url}?token=${encodeURIComponent(token)}`);
    await once(socket, "open");
    const wire = new Wire(socket);
    wire.send({ type: "subscribe_cards", subId: "n8-cards", after: null });
    await wire.take((frame) => frame.type === "cards_caught_up" && frame.subId === "n8-cards");

    const started = await wire.command({
      type: "start_thread",
      reqId: "start-n8",
      clientRequestId: "start-n8",
      kind: "user",
      title: "N8_LIVE_NOTES",
      cwd: scratch,
      modelSelection: { instanceId: "codex", model: "gpt-6-luna" },
      runtimeMode: "full-access",
      text: "Open Notes and show live screen",
    });
    const threadId = started.value?.threadId;
    if (!threadId) throw new Error("Host did not return threadId");

    // Wait for fake codex child readiness + turn/start before checking UI deadlines (AGENTS.md).
    await expect
      .poll(() => existsSync(recordPath) && readFileSync(recordPath, "utf8").includes('"method":"turn/start"'), {
        timeout: 10_000,
      })
      .toBe(true);

    await page.goto(`/?host=${encodeURIComponent(url)}&token=${encodeURIComponent(token)}`);
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await page.getByText("N8_LIVE_NOTES", { exact: true }).first().click();

    const card = page.locator('aside[aria-label="Agents on screen"] article').first();
    await expect(card).toBeVisible({ timeout: 15_000 });
    await expect(card).toContainText("N8_LIVE_NOTES");

    // Live JPEG frame arrives from the real goat2-host over WebSocket and decodes in Chromium.
    const liveImg = card.locator('img[data-live-frame="true"]');
    await expect(liveImg).toBeVisible({ timeout: 10_000 });
    const firstSrc = await liveImg.getAttribute("src");
    expect(firstSrc).toMatch(/^data:image\/jpeg;base64,\/9j\//);
    await expect
      .poll(async () => liveImg.evaluate((el: HTMLImageElement) => el.complete && el.naturalWidth > 0), {
        timeout: 5_000,
      })
      .toBe(true);

    // At v1's 500ms cadence, the card refreshes to a distinct second JPEG frame.
    await expect
      .poll(async () => liveImg.getAttribute("src"), { timeout: 5_000 })
      .not.toBe(firstSrc);

    // Take over pauses computer use host-wide, keeps the last live frame dimmed, and shows Resume.
    await card.getByRole("button", { name: "Take over" }).click();
    await expect(card).toContainText("Paused, you’re in control", { timeout: 5_000 });
    await expect(liveImg).toHaveClass(/grayscale/);
    const pausedSrc = await liveImg.getAttribute("src");

    // Resume restores live frames and refreshes to a fresh post-resume JPEG.
    await card.getByRole("button", { name: "Resume" }).click();
    await expect(card).toContainText("Working", { timeout: 5_000 });
    await expect(liveImg).not.toHaveClass(/grayscale/);
    await expect
      .poll(async () => liveImg.getAttribute("src"), { timeout: 5_000 })
      .not.toBe(pausedSrc);

    proofPassed = true;
  } finally {
    socket?.close();
    try {
      await stopHost(host, recordPath);
    } finally {
      if (proofPassed) rmSync(scratch, { recursive: true, force: true });
      else console.log("retained failure scratch:", scratch);
    }
  }
});
