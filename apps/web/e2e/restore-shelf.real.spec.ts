import { expect, test } from "@playwright/test";
import { spawn, type ChildProcess } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";
import { createInterface } from "node:readline";

const repo = resolve(process.cwd(), "../..");
const scratchRoot = resolve(homedir(), ".cache/goat2/scratch/n2/restore-shelf");
const webOrigin = `http://127.0.0.1:${Number(process.env.GOAT2_WEB_PORT ?? 5739)}`;
const token = "n2-restore-shelf-test-token";

type CodexRecord = {
  method?: string;
  pid?: number;
};

function readCodexRecords(recordPath: string): CodexRecord[] {
  if (!existsSync(recordPath)) return [];
  const records: CodexRecord[] = [];
  for (const raw of readFileSync(recordPath, "utf8").split("\n")) {
    const line = raw.trim();
    if (!line) continue;
    try {
      records.push(JSON.parse(line) as CodexRecord);
    } catch {
      // Ignore any partial trailing line if a fake child was mid-write during teardown.
    }
  }
  return records;
}

function countReadyRecords(recordPath: string): number {
  return readCodexRecords(recordPath).filter((entry) => entry.method === "ready").length;
}

type Frame = {
  type?: string;
  reqId?: string;
  subId?: string;
  threadId?: string;
  ok?: boolean;
  value?: {
    threadId?: string;
    deleteReceipt?: { receiptId: string; threadId: string };
  };
  card?: { id: string; status: string; latestRunOutcome?: string };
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
  const exited =
    child.exitCode !== null || child.signalCode !== null
      ? Promise.resolve()
      : once(child, "exit").then(() => {});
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
  const records = readCodexRecords(recordPath);
  const exitedPids = new Set(
    records
      .filter((record): record is { method: string; pid: number } => record.method === "exit" && typeof record.pid === "number")
      .map((record) => record.pid),
  );
  const readyPids = new Set(
    records
      .filter((entry): entry is { method: string; pid: number } => entry.method === "ready" && typeof entry.pid === "number")
      .map((entry) => entry.pid),
  );
  for (const pid of readyPids) {
    if (!exitedPids.has(pid)) {
      try {
        process.kill(pid, "SIGKILL");
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error;
      }
    }
    const deadline = Date.now() + 5000;
    for (;;) {
      try {
        process.kill(pid, 0);
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code === "ESRCH") break;
        throw error;
      }
      if (Date.now() >= deadline) throw new Error("Fake Codex process did not exit during teardown");
      await new Promise((resolveWait) => setTimeout(resolveWait, 25));
    }
  }
}

test("real host: delete+undo restores history, restore from Recently deleted works after reload, expired receipts are omitted", async ({
  page,
}) => {
  test.setTimeout(180_000);
  let proofPassed = false;
  const hostBin = resolve(repo, "target/debug/goat2-host");
  if (!existsSync(hostBin)) throw new Error("Build target/debug/goat2-host before running this proof");
  // AGENTS.md: overwrite this lane's fixed scratch folder at the start of each run so leftovers never accumulate.
  rmSync(scratchRoot, { recursive: true, force: true });
  mkdirSync(scratchRoot, { recursive: true });
  const dataDir = resolve(scratchRoot, "data");
  const recordPath = resolve(scratchRoot, "codex.jsonl");
  const fake = resolve(repo, "apps/web/e2e/fork-history.fake-codex.cjs");

  const host = spawn(hostBin, [], {
    cwd: repo,
    detached: true,
    stdio: ["pipe", "pipe", "ignore"],
    env: {
      ...process.env,
      GOAT2_DATA_DIR: dataDir,
      GOAT2_HOST_PORT: "0",
      GOAT2_HOST_TOKEN: token,
      GOAT2_ENGINE: "codex",
      GOAT2_CODEX_BIN: fake,
      GOAT2_DEV_ALLOWED_ORIGINS: webOrigin,
      DF3_CODEX_RECORD: recordPath,
      DF3_CODEX_TEMPLATE: resolve(repo, "crates/goat2-engine-codex/tests/fixtures/codex-0.167.0/basic.json"),
    },
  });

  let socket: WebSocket | undefined;
  try {
    const url = await hostReady(host);
    socket = new WebSocket(`${url}?token=${encodeURIComponent(token)}`);
    await once(socket, "open");
    const wire = new Wire(socket);
    wire.send({ type: "subscribe_cards", subId: "n2-cards", after: null });
    await wire.take((frame) => frame.type === "cards_caught_up" && frame.subId === "n2-cards");

    // Create 3 threads with real history so every scenario checks history preservation.
    // Codex spawns one child process per thread; wait for each new fake child to record "ready"
    // before arming the turn completion deadline (AGENTS.md fake-child deadline rule).
    const startAndFinish = async (key: string, title: string, prompt: string) => {
      const readyBefore = countReadyRecords(recordPath);
      const started = await wire.command({
        type: "start_thread",
        reqId: `start-${key}`,
        clientRequestId: `start-${key}`,
        kind: "user",
        title,
        cwd: scratchRoot,
        modelSelection: { instanceId: "codex", model: "gpt-6-luna" },
        runtimeMode: "full-access",
        text: prompt,
      });
      const tid = started.value?.threadId;
      if (!tid) throw new Error(`Host did not return threadId for ${key}`);
      await expect
        .poll(() => countReadyRecords(recordPath), { timeout: 10_000 })
        .toBeGreaterThan(readyBefore);
      await wire.take(
        (frame) =>
          frame.type === "card_changed" &&
          frame.card?.id === tid &&
          frame.card.status === "idle" &&
          frame.card.latestRunOutcome === "completed",
      );
      return tid;
    };

    const undoThreadId = await startAndFinish("undo", "N2_UNDO_THREAD", "DF3_FIRST_QUESTION");
    const shelfThreadId = await startAndFinish("shelf", "N2_SHELF_THREAD", "DF3_FIRST_QUESTION");
    const expiredThreadId = await startAndFinish("expired", "N2_EXPIRED_THREAD", "DF3_FIRST_QUESTION");

    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(`/?host=${encodeURIComponent(url)}&token=${encodeURIComponent(token)}`);
    await page.getByRole("button", { name: "Threads", exact: true }).click();

    // 1. Delete via UI row menu (existing confirmation unchanged) -> Undo on toast restores thread + history.
    const undoRow = page.locator(`[data-sidebar-row="goat2-local:${undoThreadId}"]`).first();
    await expect(undoRow).toBeVisible();
    await undoRow.click();
    await expect(page.locator(`[data-timeline="${undoThreadId}"]`)).toContainText("DF3_FIRST_ANSWER");

    await undoRow.click({ button: "right" });
    await page.getByRole("menuitem", { name: /^Delete/ }).click();
    const undoDialog = page.getByRole("alertdialog");
    await expect(undoDialog.getByRole("heading")).toHaveText('Delete thread "N2_UNDO_THREAD"?');
    await expect(undoDialog).toContainText("This permanently clears conversation history for this thread.");
    await undoDialog.getByRole("button", { name: "Confirm", exact: true }).click();
    await expect(undoDialog).toHaveCount(0);

    await expect(page.locator(`[data-sidebar-row="goat2-local:${undoThreadId}"]`)).toHaveCount(0);
    const toastViewport = page.locator('[data-slot="toast-viewport"]');
    await expect(toastViewport.locator('[data-slot="toast-title"]')).toContainText("Deleted N2_UNDO_THREAD");
    await toastViewport.getByRole("button", { name: "Undo", exact: true }).click();

    await expect(page.locator(`[data-sidebar-row="goat2-local:${undoThreadId}"]`).first()).toBeVisible();
    await expect(page.locator(`[data-timeline="${undoThreadId}"]`)).toContainText("DF3_FIRST_QUESTION");
    await expect(page.locator(`[data-timeline="${undoThreadId}"]`)).toContainText("DF3_FIRST_ANSWER");

    // 2. Delete shelfThread via UI, then delete expiredThread and backdate its expiresAt right before
    //    reload so thread-delete-receipts.json contains both an active receipt and an expired receipt
    //    when Settings › Archived threads invokes list_delete_receipts.
    const shelfRow = page.locator(`[data-sidebar-row="goat2-local:${shelfThreadId}"]`).first();
    await expect(shelfRow).toBeVisible();
    await shelfRow.click({ button: "right" });
    await page.getByRole("menuitem", { name: /^Delete/ }).click();
    const shelfDialog = page.getByRole("alertdialog");
    await expect(shelfDialog.getByRole("heading")).toHaveText('Delete thread "N2_SHELF_THREAD"?');
    await shelfDialog.getByRole("button", { name: "Confirm", exact: true }).click();
    await expect(shelfDialog).toHaveCount(0);
    await expect(page.locator(`[data-sidebar-row="goat2-local:${shelfThreadId}"]`)).toHaveCount(0);

    const expiredDel = await wire.command({
      type: "delete_thread",
      reqId: "del-expired",
      clientRequestId: "del-expired",
      threadId: expiredThreadId,
    });
    const expiredReceiptId = expiredDel.value?.deleteReceipt?.receiptId;
    if (!expiredReceiptId) throw new Error("delete_thread did not return deleteReceipt");

    const receiptsPath = resolve(dataDir, "thread-delete-receipts.json");
    const receiptsDoc = JSON.parse(readFileSync(receiptsPath, "utf8")) as {
      version: number;
      receipts: Array<{ receiptId: string; threadId: string; expiresAt: string }>;
    };
    expect(receiptsDoc.receipts.some((r) => r.threadId === shelfThreadId)).toBe(true);
    let backdated = false;
    for (const r of receiptsDoc.receipts) {
      if (r.receiptId === expiredReceiptId) {
        r.expiresAt = new Date(Date.now() - 60_000).toISOString();
        backdated = true;
      }
    }
    expect(backdated).toBe(true);
    writeFileSync(receiptsPath, `${JSON.stringify(receiptsDoc, null, 2)}\n`);

    await page.reload();
    // Wait for the reloaded client to reconnect before opening Settings › Archived threads,
    // since list_delete_receipts runs on mount and fails fast if the socket is still connecting.
    await expect(page.locator(`[data-sidebar-row="goat2-local:${undoThreadId}"]`).first()).toBeVisible();
    await page.getByRole("button", { name: "Account and settings" }).click();
    await expect(page.locator('[data-rail-account-connection="connected"]')).toBeVisible();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    await page.locator("[data-settings-nav]").getByRole("button", { name: "Archived threads", exact: true }).click();

    const shelf = page.locator("[data-soft-deleted-shelf]");
    await expect(shelf).toBeVisible();
    await expect(shelf.locator("[data-soft-deleted-loading]")).toHaveCount(0);
    const shelfItem = shelf.locator(`[data-soft-deleted-thread="${shelfThreadId}"]`);
    await expect(shelfItem).toBeVisible();
    await expect(shelfItem).toContainText("N2_SHELF_THREAD");
    await expect(shelfItem).toContainText("7 days left");
    await expect(shelf.locator("[data-soft-deleted-count]")).toHaveText("1");
    await expect(shelf.locator(`[data-soft-deleted-thread="${expiredThreadId}"]`)).toHaveCount(0);
    await expect(shelf).not.toContainText("N2_EXPIRED_THREAD");

    await shelfItem.getByRole("button", { name: "Restore N2_SHELF_THREAD", exact: true }).click();
    await expect(shelfItem).toHaveCount(0);
    await expect(shelf.locator("[data-soft-deleted-count]")).toHaveText("0");

    await page.getByRole("button", { name: "Threads", exact: true }).click();
    const restoredRow = page.locator(`[data-sidebar-row="goat2-local:${shelfThreadId}"]`).first();
    await expect(restoredRow).toBeVisible();
    await restoredRow.click();
    await expect(page.locator(`[data-timeline="${shelfThreadId}"]`)).toContainText("DF3_FIRST_QUESTION");
    await expect(page.locator(`[data-timeline="${shelfThreadId}"]`)).toContainText("DF3_FIRST_ANSWER");

    proofPassed = true;
  } finally {
    try {
      socket?.close();
    } catch {
      // Ignore close errors during teardown.
    }
    try {
      await stopHost(host, recordPath);
    } finally {
      if (proofPassed) rmSync(scratchRoot, { recursive: true, force: true });
      else console.log("retained failure scratch:", scratchRoot);
    }
  }
});
