import { expect, test } from "@playwright/test";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";
import { createInterface } from "node:readline";

const repo = resolve(process.cwd(), "../..");
const root = resolve(homedir(), ".cache/goat2/scratch/n1/details-states-e2e");
const origin = `http://127.0.0.1:${Number(process.env.GOAT2_WEB_PORT ?? 5741)}`;
const token = "n1-details-states-test";

test("real goat2-host: Verdict 98 CUA apps states (32px spacer, >300ms loading, error+Retry focus, EN/KO, checkpoint gate) and turn memory retry", async ({ page }) => {
  mkdirSync(root, { recursive: true });
  const run = resolve(root, `run-${process.pid}-${Date.now()}`);
  rmSync(run, { recursive: true, force: true });
  mkdirSync(run, { recursive: true });
  const work = resolve(run, "project");
  mkdirSync(work, { recursive: true });
  execFileSync("git", ["init", "-q", work]);

  const host = spawn(resolve(repo, "target/debug/goat2-host"), [], {
    cwd: repo,
    stdio: ["pipe", "pipe", "ignore"],
    env: {
      ...process.env,
      GOAT2_DATA_DIR: resolve(run, "data"),
      GOAT2_HOST_PORT: "0",
      GOAT2_HOST_TOKEN: token,
      GOAT2_DEV_ALLOWED_ORIGINS: origin,
    },
  });

  let socket: WebSocket | undefined;
  try {
    const lines = createInterface({ input: host.stdout! });
    const [line] = await Promise.race([
      once(lines, "line") as Promise<[string]>,
      once(host, "exit").then(() => { throw new Error("Host exited before readiness"); }),
      new Promise<never>((_, reject) => setTimeout(() => reject(new Error("Host readiness timed out")), 15_000)),
    ]);
    lines.close();
    host.stdout!.resume();
    const { wsUrl } = JSON.parse(line) as { wsUrl: string };

    socket = new WebSocket(`${wsUrl}?token=${encodeURIComponent(token)}`);
    await once(socket, "open");
    const pending = new Map<string, (frame: Record<string, unknown>) => void>();
    let hostStatusAppsCapability: boolean | null = null;
    socket.addEventListener("message", (event) => {
      const frame = JSON.parse(String(event.data)) as Record<string, unknown>;
      if (frame.type === "host_status" && typeof frame.computerUseApps === "boolean") {
        hostStatusAppsCapability = frame.computerUseApps;
      }
      const reqId = typeof frame.reqId === "string" ? frame.reqId : null;
      if (reqId && pending.has(reqId)) {
        const resolveFrame = pending.get(reqId)!;
        pending.delete(reqId);
        resolveFrame(frame);
      }
    });
    const command = async (frame: Record<string, unknown> & { reqId: string }) => {
      const response = new Promise<Record<string, unknown>>((resolveFrame) => pending.set(frame.reqId, resolveFrame));
      socket!.send(JSON.stringify(frame));
      const result = await response;
      if (!result.ok) throw new Error(`Host rejected ${String(frame.type)}: ${JSON.stringify(result.error)}`);
      return result.value as Record<string, unknown>;
    };

    // Subscribe to host_status to verify real host capability.
    socket.send(JSON.stringify({ type: "subscribe_host_status", subId: "probe" }));
    await expect.poll(() => hostStatusAppsCapability, { timeout: 5_000 }).toBe(true);

    const created = await command({
      type: "create_project",
      reqId: "p1",
      clientRequestId: "p1",
      title: "Details States Project",
      workspaceRoot: work,
    });
    const projectId = (created.projectCreated as { id: string }).id;
    const thread = await command({
      type: "start_thread",
      reqId: "t1",
      clientRequestId: "t1",
      kind: "user",
      title: "Details States Thread",
      cwd: work,
      projectId,
      modelSelection: { instanceId: "codex", model: "test-model" },
    });
    const threadId = thread.threadId as string;

    // Verify real host answers list_computer_use_apps directly.
    const listed = await command({
      type: "list_computer_use_apps",
      reqId: "cua-direct",
      clientRequestId: "cua-direct",
      threadId,
    });
    expect(listed.computerUseApps).toEqual({ threadId, apps: [] });

    // Seed a real persisted TurnMemoryReceipt for (threadId, "run-mem") in this scratch data dir
    // so the real goat2-host lazy-loads and returns it on the retry after attempt 1 fails.
    const receiptsDir = resolve(run, "data", "memory", ".receipts");
    mkdirSync(receiptsDir, { recursive: true });
    writeFileSync(
      resolve(receiptsDir, `${threadId}.json`),
      JSON.stringify([
        {
          threadId,
          turnId: "run-mem",
          entries: [
            {
              id: "entry-real-1",
              kind: "recalled",
              excerpt: "Real host recovered memory excerpt",
              recordedAt: "2026-12-03T00:00:02Z",
            },
          ],
          recalledIds: ["mem-real-1"],
          writtenIds: [],
          truncated: false,
          incomplete: false,
          updatedAt: "2026-12-03T00:00:02Z",
        },
      ]),
      "utf8",
    );

    // Intercept WS to observe quiet-read suppression and test Verdict 98 slow/error/retry states
    // plus turn-memory receipt retry while proxying everything to the real goat2-host.
    let listReadCount = 0;
    let targetMemoryAttempts = 0;
    const targetForwardedReqIds = new Set<string>();
    let targetMemoryReceiptReturned = false;
    let mode: "quiet" | "delay_then_fail" | "pass_through" = "quiet";
    let releaseDelay: (() => void) | null = null;
    let realCard: Record<string, unknown> = {};
    let injectCheckpointOnly = false;
    let injectCuaReadTrigger = false;

    await page.routeWebSocket(new RegExp(wsUrl.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")), (ws) => {
      const server = ws.connectToServer();
      ws.onMessage((raw) => {
        if (typeof raw === "string") {
          try {
            const frame = JSON.parse(raw) as Record<string, unknown>;
            if (
              frame.type === "memory_turn_receipt" &&
              frame.threadId === threadId &&
              frame.turnId === "run-mem"
            ) {
              targetMemoryAttempts += 1;
              if (targetMemoryAttempts === 1) {
                ws.send(JSON.stringify({
                  type: "command_result",
                  reqId: frame.reqId,
                  ok: false,
                  error: {
                    code: "unavailable",
                    reason: "disconnected",
                    message: "Transient memory error",
                    retryable: true,
                  },
                }));
                return;
              }
              if (typeof frame.reqId === "string") {
                targetForwardedReqIds.add(frame.reqId);
              }
            }
            if (frame.type === "list_computer_use_apps") {
              listReadCount += 1;
              if (mode === "delay_then_fail") {
                const reqId = frame.reqId;
                releaseDelay = () => {
                  ws.send(JSON.stringify({
                    type: "command_result",
                    reqId,
                    ok: false,
                    error: {
                      code: "permission_denied",
                      reason: "denied",
                      message: "Permission denied",
                      retryable: false,
                    },
                  }));
                };
                return;
              }
            }
          } catch {
            // Non-JSON frames pass through untouched.
          }
        }
        server.send(raw);
      });
      server.onMessage((raw) => {
        if (typeof raw === "string") {
          try {
            const frame = JSON.parse(raw) as Record<string, unknown>;
            if (frame.type === "card_upsert" && typeof frame.card === "object" && frame.card !== null && (frame.card as { id?: string }).id === threadId) {
              realCard = frame.card as Record<string, unknown>;
            }
            if (
              frame.type === "command_result" &&
              frame.ok === true &&
              typeof frame.reqId === "string" &&
              targetForwardedReqIds.has(frame.reqId) &&
              typeof frame.value === "object" &&
              frame.value !== null &&
              typeof (frame.value as { memoryTurnReceipt?: { turnId?: string } }).memoryTurnReceipt === "object" &&
              (frame.value as { memoryTurnReceipt?: { turnId?: string } }).memoryTurnReceipt?.turnId === "run-mem"
            ) {
              targetMemoryReceiptReturned = true;
            }
            if (frame.type === "thread_caught_up" && frame.threadId === threadId) {
              if (injectCheckpointOnly) {
                ws.send(JSON.stringify({
                  type: "thread_event",
                  subId: frame.subId,
                  threadId,
                  line: {
                    seq: 2,
                    at: "2026-12-03T00:00:00Z",
                    type: "checkpoint",
                    card: realCard,
                    fold: {
                      activeRunId: null,
                      activeRunInputIds: [],
                      activeRunReachedEngine: false,
                      queuedInputs: [],
                      heldInputs: [],
                      openRequests: [],
                      runningChildIds: [],
                      lastRunOutcome: null,
                      counters: { turns: 0, unread: 0 },
                    },
                  },
                }));
              } else if (injectCuaReadTrigger) {
                ws.send(JSON.stringify({
                  type: "thread_event",
                  subId: frame.subId,
                  threadId,
                  line: {
                    seq: 2,
                    at: "2026-12-03T00:00:00Z",
                    type: "item.completed",
                    runId: "run-cua",
                    item: {
                      id: "user-1",
                      threadId,
                      runId: "run-cua",
                      providerThreadId: null,
                      providerTurnId: null,
                      nativeItemRef: null,
                      parentItemId: null,
                      ordinal: 1,
                      status: "completed",
                      title: null,
                      startedAt: "2026-12-03T00:00:00Z",
                      completedAt: "2026-12-03T00:00:00Z",
                      updatedAt: "2026-12-03T00:00:00Z",
                      type: "user_message",
                      createdBy: "user",
                      creationSource: "web",
                      messageId: "msg-1",
                      inputIntent: "turn_start",
                      text: "Check memory receipt retry",
                      attachments: [],
                    },
                  },
                }));
                ws.send(JSON.stringify({
                  type: "thread_event",
                  subId: frame.subId,
                  threadId,
                  line: {
                    seq: 3,
                    at: "2026-12-03T00:00:01Z",
                    type: "item.completed",
                    runId: "run-cua",
                    item: {
                      id: "cell-1",
                      threadId,
                      runId: "run-cua",
                      providerThreadId: null,
                      providerTurnId: null,
                      nativeItemRef: null,
                      parentItemId: null,
                      ordinal: 2,
                      status: "completed",
                      title: null,
                      startedAt: "2026-12-03T00:00:01Z",
                      completedAt: "2026-12-03T00:00:01Z",
                      updatedAt: "2026-12-03T00:00:01Z",
                      type: "screen_cell",
                      action: "observe",
                      cellStatus: "completed",
                      durationMs: 10,
                      images: [],
                    },
                  },
                }));
                ws.send(JSON.stringify({
                  type: "thread_event",
                  subId: frame.subId,
                  threadId,
                  line: {
                    seq: 4,
                    at: "2026-12-03T00:00:02Z",
                    type: "item.completed",
                    runId: "run-mem",
                    item: {
                      id: "user-mem",
                      threadId,
                      runId: "run-mem",
                      providerThreadId: null,
                      providerTurnId: null,
                      nativeItemRef: null,
                      parentItemId: null,
                      ordinal: 3,
                      status: "completed",
                      title: null,
                      startedAt: "2026-12-03T00:00:02Z",
                      completedAt: "2026-12-03T00:00:02Z",
                      updatedAt: "2026-12-03T00:00:02Z",
                      type: "user_message",
                      createdBy: "user",
                      creationSource: "web",
                      messageId: "msg-mem",
                      inputIntent: "turn_start",
                      text: "Unfolded turn for memory receipt retry",
                      attachments: [],
                    },
                  },
                }));
              }
            }
          } catch {
            // Pass through.
          }
        }
        ws.send(raw);
      });
    });

    // 1. ACC checkpoint fix: contiguous history with a checkpoint line and no CUA activity
    // must NOT trigger list_computer_use_apps and must render confirmed empty copy + Always allow hint.
    injectCheckpointOnly = true;
    await page.goto(`/?host=${encodeURIComponent(wsUrl)}&token=${encodeURIComponent(token)}`);
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    const threadsFold = page.getByRole("button", { name: /^Threads \d+$/ });
    if (await threadsFold.isVisible() && await threadsFold.getAttribute("aria-expanded") !== "true") {
      await threadsFold.click();
    }
    await page.getByText("Details States Thread", { exact: true }).first().click();

    const cuaSection = page.locator("[data-computer-use-apps-section]");
    if (!await cuaSection.isVisible()) {
      await page.getByRole("button", { name: "Toggle thread details panel" }).click();
    }
    await expect(cuaSection).toBeVisible({ timeout: 15_000 });
    await expect(cuaSection).toContainText("Apps GOAT may control in this conversation");
    await expect(cuaSection).toContainText("No apps are always allowed in this conversation.");
    await expect(cuaSection).toContainText("Always allow");
    expect(listReadCount).toBe(0);

    // Verify Korean localization through webT.
    await page.evaluate(() => { document.documentElement.lang = "ko"; });
    await expect(cuaSection).toContainText("이 대화에서 GOAT가 제어할 수 있는 앱");
    await expect(cuaSection).toContainText("이 대화에서 항상 허용된 앱이 없어요.");
    await expect(cuaSection).toContainText("항상 허용");
    await page.evaluate(() => { document.documentElement.lang = "en"; });

    // 2. Verdict #98: when a read IS triggered, verify 0-300ms 32px aria-busy blank spacer,
    // >300ms "Loading allowed apps…", final failure with >=24px Retry, and manual Retry focus -> h3.
    injectCheckpointOnly = false;
    injectCuaReadTrigger = true;
    mode = "delay_then_fail";
    listReadCount = 0;
    targetMemoryAttempts = 0;
    targetForwardedReqIds.clear();
    targetMemoryReceiptReturned = false;

    await page.addInitScript(() => {
      const win = window as unknown as {
        __cuaSpacerObservation?: {
          seen: boolean;
          ariaBusy: string | null;
          height: number;
          text: string;
        };
      };
      const record = () => {
        const el = document.querySelector<HTMLElement>("[data-computer-use-apps-loading-spacer]");
        if (!el) return;
        const height = Math.round(el.getBoundingClientRect().height);
        const prev = win.__cuaSpacerObservation;
        if (!prev || height > prev.height) {
          win.__cuaSpacerObservation = {
            seen: true,
            ariaBusy: el.getAttribute("aria-busy"),
            height,
            text: el.textContent ?? "",
          };
        }
      };
      const observer = new MutationObserver(() => {
        record();
        requestAnimationFrame(record);
      });
      observer.observe(document, {
        childList: true,
        subtree: true,
        attributes: true,
      });
    });

    await page.reload();
    const threadRow2 = page.getByText("Details States Thread", { exact: true }).first();
    if (!await cuaSection.isVisible()) {
      const threadsBtn = page.getByRole("button", { name: "Threads", exact: true });
      if (await threadsBtn.isVisible()) {
        await threadsBtn.click();
      }
      if (!await threadRow2.isVisible()) {
        const threadsFold2 = page.getByRole("button", { name: /^Threads \d+$/ });
        if (await threadsFold2.isVisible()) await threadsFold2.click();
      }
      if (await threadRow2.isVisible()) {
        await threadRow2.click();
      }
      if (!await cuaSection.isVisible()) {
        await page.getByRole("button", { name: "Toggle thread details panel" }).click();
      }
    }
    await expect(cuaSection).toBeVisible({ timeout: 15_000 });
    await expect.poll(() => listReadCount, { timeout: 5_000 }).toBe(1);

    // 0-300ms blank loading phase must render the 32px aria-busy blank spacer.
    await expect.poll(
      () =>
        page.evaluate(() => (window as unknown as {
          __cuaSpacerObservation?: {
            seen: boolean;
            ariaBusy: string | null;
            height: number;
            text: string;
          };
        }).__cuaSpacerObservation ?? null),
      { timeout: 2_000 },
    ).toEqual({
      seen: true,
      ariaBusy: "true",
      height: 32,
      text: "",
    });

    // Must never show empty copy while loading; after 300ms must show "Loading allowed apps…".
    await expect(cuaSection).not.toContainText("No apps are always allowed");
    await expect(cuaSection).toContainText("Loading allowed apps…", { timeout: 2_000 });

    // Fail the in-flight read with 4xx (permission_denied): transitions to error + >=24px Retry.
    releaseDelay?.();
    await expect(cuaSection).toContainText("Couldn't load allowed apps.", { timeout: 3_000 });
    await expect(cuaSection).not.toContainText("No apps are always allowed");
    const retryBtn = cuaSection.getByRole("button", { name: "Retry" });
    await expect(retryBtn).toBeVisible();
    const box = await retryBtn.boundingBox();
    expect(box?.height ?? 0).toBeGreaterThanOrEqual(24);
    await expect(cuaSection.locator('[role="status"]')).toContainText("Couldn't load allowed apps.");

    // Click Retry -> passes through to real goat2-host -> succeeds -> focuses heading (tabindex=-1).
    mode = "pass_through";
    await retryBtn.click();
    await expect(cuaSection).toContainText("No apps are always allowed in this conversation.", { timeout: 5_000 });
    await expect(retryBtn).toHaveCount(0);
    const activeTag = await page.evaluate(() => ({
      tag: document.activeElement?.tagName ?? null,
      tabIndex: document.activeElement?.getAttribute("tabindex") ?? null,
      text: document.activeElement?.textContent ?? null,
    }));
    expect(activeTag.tag).toBe("H3");
    expect(activeTag.tabIndex).toBe("-1");
    expect(activeTag.text).toContain("Apps GOAT may control in this conversation");

    // 3. UX-MEMORY-RECEIPT-NO-RETRY: after attempt 1 for (threadId, "run-mem") failed, the scheduler
    // must automatically retry that exact (threadId, "run-mem") key, receive the persisted receipt from
    // the real goat2-host, and render its recovered excerpt without reopening the timeline.
    await expect.poll(() => targetMemoryAttempts, { timeout: 5_000 }).toBeGreaterThanOrEqual(2);
    await expect.poll(() => targetMemoryReceiptReturned, { timeout: 5_000 }).toBe(true);
    const memoryRow = page.locator('[data-turn-memory="recalled"] [role="button"]').first();
    await expect(memoryRow).toBeVisible({ timeout: 5_000 });
    await expect(memoryRow).toContainText("Recalled 1 memory");
    await memoryRow.click();
    await expect(page.getByText("Real host recovered memory excerpt")).toBeVisible({ timeout: 5_000 });
  } finally {
    socket?.close();
    const exited =
      host.exitCode !== null || host.signalCode !== null
        ? Promise.resolve()
        : once(host, "exit").then(() => {});
    host.stdin?.end();
    const graceful = await Promise.race([
      exited.then(() => true),
      new Promise<false>((done) => setTimeout(() => done(false), 5_000)),
    ]);
    if (!graceful) {
      host.kill("SIGKILL");
      await exited;
    }
    rmSync(run, { recursive: true, force: true });
  }
});
