import { expect, test } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync } from "node:fs";
import { join } from "node:path";
import {
  addProjectViaUi,
  composerTextbox,
  createGitProject,
  openThreadsMode,
  saveFailureArtifacts,
  selectModelAndEffort,
  sendComposerMessage,
  startRealHost,
  waitForRunToFinish,
  waitForTimelineText,
  type ManagedHost,
} from "./harness";

test.setTimeout(300_000);

interface WireCommandResult {
  type: "command_result";
  reqId: string;
  ok: boolean;
  value?: { threadId?: string; deduped?: boolean };
  error?: { code?: string; reason?: string; message?: string };
}

async function openWire(host: ManagedHost) {
  const u = new URL(host.wsUrl);
  const ticketResp = await fetch(`http://${u.host}/auth/ws-ticket`, {
    method: "POST",
    headers: { Authorization: `Bearer ${host.token}` },
  });
  if (!ticketResp.ok) throw new Error(`ws-ticket failed: ${ticketResp.status}`);
  const { ticket } = (await ticketResp.json()) as { ticket?: string };
  if (!ticket) throw new Error("missing ws-ticket");
  u.searchParams.delete("token");
  u.searchParams.set("ticket", ticket);

  const ws = new WebSocket(u.toString());
  const frames: Record<string, unknown>[] = [];
  const listeners = new Set<(f: Record<string, unknown>) => void>();

  await new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("WS open timeout")), 15_000);
    ws.addEventListener("open", () => {
      clearTimeout(timer);
      resolve();
    });
    ws.addEventListener("error", () => {
      clearTimeout(timer);
      reject(new Error("WS error"));
    });
  });

  ws.addEventListener("message", (ev) => {
    try {
      const parsed = JSON.parse(String(ev.data)) as Record<string, unknown>;
      frames.push(parsed);
      for (const cb of listeners) cb(parsed);
    } catch {
      /* ignore */
    }
  });

  let seq = 0;
  const timers = new Set<ReturnType<typeof setTimeout>>();
  function sendRaw(body: Record<string, unknown>, clientRequestId?: string): { reqId: string; promise: Promise<WireCommandResult> } {
    const reqId = `d35-req-${++seq}`;
    const cid = clientRequestId ?? `d35-cid-${seq}-${Date.now()}`;
    ws.send(JSON.stringify({ ...body, reqId, clientRequestId: cid }));
    const promise = new Promise<WireCommandResult>((resolve, reject) => {
      const existing = frames.find((f) => f.type === "command_result" && f.reqId === reqId);
      if (existing) {
        resolve(existing as unknown as WireCommandResult);
        return;
      }
      const timer = setTimeout(() => {
        timers.delete(timer);
        listeners.delete(onFrame);
        reject(new Error(`WS command timeout for ${String(body.type)} (${reqId})`));
      }, 35_000);
      timers.add(timer);
      const onFrame = (f: Record<string, unknown>) => {
        if (f.type === "command_result" && f.reqId === reqId) {
          clearTimeout(timer);
          timers.delete(timer);
          listeners.delete(onFrame);
          resolve(f as unknown as WireCommandResult);
        }
      };
      listeners.add(onFrame);
    });
    return { reqId, promise };
  }

  return {
    sendRaw,
    close: () => {
      for (const t of timers) clearTimeout(t);
      timers.clear();
      listeners.clear();
      try {
        ws.close();
      } catch {
        /* ignore */
      }
    },
  };
}

function countThreadDirs(host: ManagedHost): number {
  const dir = join(host.dataDir, "threads");
  if (!existsSync(dir)) return 0;
  return readdirSync(dir).filter((name) => name.startsWith("thr_")).length;
}

function countWorktrees(repo: string): number {
  const out = execFileSync("git", ["worktree", "list", "--porcelain"], { cwd: repo, encoding: "utf8" });
  return out.split(/\r?\n/).filter((l) => l.startsWith("worktree ")).length;
}

test("D35 local start dedupe and post-cancel worktree/local restart stay fast without hanging", async ({ page }) => {
  let host: ManagedHost | null = null;
  const metrics: Record<string, unknown> = {};
  try {
    host = await startRealHost("D35");
    const project = createGitProject("D35");
    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");

    const threadsBeforeA = countThreadDirs(host);

    // (a) Standard new local thread starts and completes a real turn.
    await sendComposerMessage(page, "Reply with exactly: ACC_D35_A_OK");
    await waitForTimelineText(page, "ACC_D35_A_OK", 90_000);
    await waitForRunToFinish(page);
    expect(countThreadDirs(host)).toBe(threadsBeforeA + 1);
    metrics.a_localStart = "PASS";

    // (b1) UI double-Send on a new thread -> exactly ONE thread and ONE run.
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");
    const threadsBeforeB1 = countThreadDirs(host);
    const box = composerTextbox(page);
    await expect(box).toBeVisible({ timeout: 15_000 });
    await box.click();
    await box.fill("Reply with exactly: ACC_D35_B_UI_ONCE");
    const sendBtn = page.getByRole("button", { name: "Send", exact: true });
    await expect(sendBtn).toBeEnabled({ timeout: 10_000 });
    // Trigger rapid double send (click + Enter immediately back-to-back).
    await Promise.allSettled([sendBtn.click(), box.press("Enter")]);
    await waitForTimelineText(page, "ACC_D35_B_UI_ONCE", 90_000);
    await waitForRunToFinish(page);
    expect(countThreadDirs(host)).toBe(threadsBeforeB1 + 1);
    const userMessagesB1 = await page.locator('[data-timeline] [data-timeline-row-kind="message"][data-message-role="user"]').count();
    expect(userMessagesB1).toBe(1);
    metrics.b_uiDoubleSend = "PASS";

    // (b2) Host wire concurrent duplicate start_thread (same clientRequestId, worktree mode) -> ONE thread + ONE worktree.
    const wireB = await openWire(host);
    try {
      const threadsBeforeB2 = countThreadDirs(host);
      const wtBeforeB2 = countWorktrees(project);
      const dupCid = `d35-dup-wt-${Date.now()}`;
      const body = {
        type: "start_thread",
        kind: "user",
        title: "D35 Wire Dedupe Worktree",
        cwd: project,
        modelSelection: { instanceId: "codex", model: "gpt-6.1-terra" },
        text: "Reply with exactly: ACC_D35_B2_WT_OK",
        workspaceStrategy: { type: "worktree", baseRef: "main", startFromOrigin: false },
      };
      const first = wireB.sendRaw(body, dupCid);
      const second = wireB.sendRaw(body, dupCid);
      const [r1, r2] = await Promise.all([first.promise, second.promise]);
      expect(r1.ok).toBe(true);
      expect(r2.ok).toBe(true);
      expect(r1.value?.threadId).toBeTruthy();
      expect(r2.value?.threadId).toBe(r1.value?.threadId);
      expect(countThreadDirs(host)).toBe(threadsBeforeB2 + 1);
      await expect.poll(() => countWorktrees(project), { timeout: 20_000 }).toBe(wtBeforeB2 + 1);
      await page.waitForTimeout(1_000);
      expect(countWorktrees(project)).toBe(wtBeforeB2 + 1);
      metrics.b_wireDuplicateStart = "PASS";
    } finally {
      wireB.close();
    }

    // (c1) UI: New worktree start -> Stop while preparing/starting -> immediately start again from New thread.
    // Note: UI has no mid-start_thread cancel button while 'Starting thread…' is in flight; Stop is offered once the thread opens.
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");
    const toolbar = page.locator("[data-new-thread-toolbar]");
    await toolbar.locator("[data-composer-context-control]").filter({ hasText: /Local|New worktree/ }).first().click();
    await page.getByRole("menuitemradio", { name: "New worktree" }).click();
    await expect(toolbar).toContainText("New worktree");

    await sendComposerMessage(page, "Run sleep 15 in a shell and reply ACC_D35_C1_NEVER");
    const stopBtn = page.getByRole("button", { name: "Stop", exact: true });
    await expect(stopBtn).toBeVisible({ timeout: 25_000 });
    await stopBtn.click();
    await expect(stopBtn).toHaveCount(0, { timeout: 20_000 });

    // Start again in New worktree mode immediately and measure start latency.
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");
    await toolbar.locator("[data-composer-context-control]").filter({ hasText: /Local|New worktree/ }).first().click();
    await page.getByRole("menuitemradio", { name: "New worktree" }).click();
    const c1StartMs = Date.now();
    await sendComposerMessage(page, "Reply with exactly: ACC_D35_C1_SECOND_OK");
    // Wait for the new thread timeline to appear (proving start_thread returned without hanging toward 30s).
    await expect(page.locator("[data-timeline]").first()).toBeVisible({ timeout: 25_000 });
    const c1OpenSec = Number(((Date.now() - c1StartMs) / 1000).toFixed(2));
    metrics.c_uiWorktreeRestartOpenSec = c1OpenSec;
    expect(c1OpenSec).toBeLessThan(15);
    await waitForTimelineText(page, "ACC_D35_C1_SECOND_OK", 90_000);
    await waitForRunToFinish(page);
    metrics.c_uiWorktreeRestart = "PASS";

    // (c2) Host wire: fire worktree start_thread and drop the socket immediately (mid-prepare abandon),
    // then issue a retry with same cid and a fresh start_thread -> must return in a few seconds, not hang 30s.
    const abandonedWtWire = await openWire(host);
    const wtCancelCid = `d35-wt-drop-${Date.now()}`;
    const wtBody = {
      type: "start_thread",
      kind: "user",
      title: "D35 Wire Abandoned Worktree",
      cwd: project,
      modelSelection: { instanceId: "codex", model: "gpt-6.1-terra" },
      workspaceStrategy: { type: "worktree", baseRef: "main", startFromOrigin: false },
    };
    abandonedWtWire.sendRaw(wtBody, wtCancelCid);
    abandonedWtWire.close();

    const wireC2 = await openWire(host);
    try {
      const t0 = Date.now();
      const retrySameCid = await wireC2.sendRaw(wtBody, wtCancelCid).promise;
      const retrySameSec = Number(((Date.now() - t0) / 1000).toFixed(2));
      const t1 = Date.now();
      const freshWt = await wireC2.sendRaw(
        { ...wtBody, title: "D35 Wire Fresh After Drop" },
        `d35-wt-fresh-${Date.now()}`,
      ).promise;
      const freshSec = Number(((Date.now() - t1) / 1000).toFixed(2));
      metrics.c_wireWorktreeRetrySameCidSec = retrySameSec;
      metrics.c_wireWorktreeFreshSec = freshSec;
      expect(retrySameCid.ok).toBe(true);
      expect(freshWt.ok).toBe(true);
      expect(retrySameSec).toBeLessThan(15);
      expect(freshSec).toBeLessThan(15);
      metrics.c_wireWorktreeAfterDrop = "PASS";
    } finally {
      wireC2.close();
    }

    // (d1) UI: Local (non-worktree) start -> Stop immediately -> start again -> measure seconds.
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");
    await toolbar.locator("[data-composer-context-control]").filter({ hasText: /Local|New worktree/ }).first().click();
    await page.getByRole("menuitemradio", { name: "Local" }).click();
    await sendComposerMessage(page, "Run sleep 15 in a shell and reply ACC_D35_D1_NEVER");
    await expect(stopBtn).toBeVisible({ timeout: 25_000 });
    await stopBtn.click();
    await expect(stopBtn).toHaveCount(0, { timeout: 20_000 });

    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");
    const d1StartMs = Date.now();
    await sendComposerMessage(page, "Reply with exactly: ACC_D35_D1_SECOND_OK");
    await expect(page.locator("[data-timeline]").first()).toBeVisible({ timeout: 25_000 });
    const d1OpenSec = Number(((Date.now() - d1StartMs) / 1000).toFixed(2));
    metrics.d_uiLocalRestartOpenSec = d1OpenSec;
    expect(d1OpenSec).toBeLessThan(15);
    await waitForTimelineText(page, "ACC_D35_D1_SECOND_OK", 90_000);
    await waitForRunToFinish(page);
    metrics.d_uiLocalRestart = "PASS";

    // (d2) Host wire: drop WS immediately during local start_thread, then retry same cid and fresh start.
    const abandonedLocalWire = await openWire(host);
    const localCancelCid = `d35-local-drop-${Date.now()}`;
    const localBody = {
      type: "start_thread",
      kind: "user",
      title: "D35 Wire Abandoned Local",
      cwd: project,
      modelSelection: { instanceId: "codex", model: "gpt-6.1-terra" },
    };
    abandonedLocalWire.sendRaw(localBody, localCancelCid);
    abandonedLocalWire.close();

    const wireD2 = await openWire(host);
    try {
      const t0 = Date.now();
      const retryLocal = await wireD2.sendRaw(localBody, localCancelCid).promise;
      const retryLocalSec = Number(((Date.now() - t0) / 1000).toFixed(2));
      const t1 = Date.now();
      const freshLocal = await wireD2.sendRaw(
        { ...localBody, title: "D35 Wire Fresh Local After Drop" },
        `d35-local-fresh-${Date.now()}`,
      ).promise;
      const freshLocalSec = Number(((Date.now() - t1) / 1000).toFixed(2));
      metrics.d_wireLocalRetrySameCidSec = retryLocalSec;
      metrics.d_wireLocalFreshSec = freshLocalSec;
      expect(retryLocal.ok).toBe(true);
      expect(freshLocal.ok).toBe(true);
      expect(retryLocalSec).toBeLessThan(15);
      expect(freshLocalSec).toBeLessThan(15);
      metrics.d_wireLocalAfterDrop = "PASS";
    } finally {
      wireD2.close();
    }

    console.log(`D35_METRICS=${JSON.stringify(metrics)}`);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D35", `${String(err)}\nmetrics=${JSON.stringify(metrics)}`);
    throw err;
  } finally {
    await host?.stop();
  }
});
