import { expect, test } from "@playwright/test";
import { existsSync, readFileSync, writeFileSync, mkdirSync } from "node:fs";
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

test.setTimeout(360_000);

interface SendPathEntry {
  at: string;
  elapsedUs: number;
  lockWaitUs: number;
  lockHolder: string | null;
  lockHoldMs: number | null;
  stages: Array<[string, number]>;
}

function readSendPathEntries(host: ManagedHost): SendPathEntry[] {
  const logPath = join(host.dataDir, "logs/host.jsonl");
  if (!existsSync(logPath)) return [];
  const lines = readFileSync(logPath, "utf8").split(/\r?\n/);
  const out: SendPathEntry[] = [];
  for (const line of lines) {
    if (!line || !line.includes("send_path")) continue;
    try {
      const parsed = JSON.parse(line) as {
        at?: string;
        category?: string;
        message?: string;
        fields?: Record<string, unknown>;
      };
      if (parsed.category !== "send_path") continue;
      const fields = parsed.fields ?? {};
      const elapsedUs = Number(fields.elapsedUs ?? fields.elapsed_us ?? 0);
      const rawStages = Array.isArray(fields.stages) ? (fields.stages as Array<[string, number]>) : [];
      const waitStage = rawStages.find(([name]) => name === "command_lock_wait");
      const acqStage = rawStages.find(([name]) => name === "command_lock_acquired");
      const lockWaitUs =
        waitStage && acqStage ? Math.max(0, Number(acqStage[1]) - Number(waitStage[1])) : 0;
      const rawHolderAtWait = fields.commandLockHolderAtWait;
      const rawHolderAt500 = fields.commandLockHolderAt500ms;
      const lockHolder =
        Array.isArray(rawHolderAt500) && typeof rawHolderAt500[0] === "string"
          ? rawHolderAt500[0]
          : typeof rawHolderAtWait === "string"
            ? rawHolderAtWait
            : typeof fields.lockHolder === "string"
              ? fields.lockHolder
              : null;
      const lockHoldMs =
        Array.isArray(rawHolderAt500) && typeof rawHolderAt500[1] === "number"
          ? rawHolderAt500[1]
          : null;
      out.push({
        at: String(parsed.at ?? ""),
        elapsedUs,
        lockWaitUs,
        lockHolder,
        lockHoldMs,
        stages: rawStages,
      });
    } catch {
      /* ignore partial line */
    }
  }
  return out;
}

function seedTwentyTurns(host: ManagedHost, threadId: string, project: string) {
  const tDir = join(host.dataDir, "threads", threadId);
  mkdirSync(tDir, { recursive: true });
  const epoch = "d37b-20turns-epoch";
  const lines: string[] = [JSON.stringify({ v: 1, epoch })];
  let seq = 0;
  const now = Date.now() - 120_000;
  const ts = (offsetMs: number) => new Date(now + offsetMs).toISOString();
  const engine = {
    providerInstanceId: "codex",
    modelSelection: { instanceId: "codex", model: "gpt-6.1-terra" },
    runtimeMode: "full-access",
    cwd: project,
  };
  lines.push(
    JSON.stringify({
      v: 1,
      seq: ++seq,
      at: ts(0),
      type: "thread.created",
      kind: "user",
      title: "D37b Twenty Turn Restart Thread",
      projectId: null,
      botId: null,
      parent: null,
      engine,
      followUpMode: "steer",
    }),
  );
  for (let i = 1; i <= 20; i++) {
    const tBase = i * 2_000;
    const inputId = `in_d37b_${i}`;
    const runId = `run_d37b_${i}`;
    lines.push(
      JSON.stringify({
        v: 1,
        seq: ++seq,
        at: ts(tBase),
        type: "input.accepted",
        inputId,
        from: { kind: "user" },
        mode: "steer",
        text: `Seeded user turn ${i} for memory_turn_receipt load`,
        clientRequestId: `cid_d37b_${i}`,
        startsRun: true,
      }),
    );
    lines.push(
      JSON.stringify({
        v: 1,
        seq: ++seq,
        at: ts(tBase + 100),
        type: "run.started",
        runId,
        inputIds: [inputId],
        generation: 1,
        engineRef: { driver: "codex", id: "codex_d37b_seeded" },
      }),
    );
    lines.push(
      JSON.stringify({
        v: 1,
        seq: ++seq,
        at: ts(tBase + 500),
        type: "item.completed",
        runId,
        item: {
          id: `msg_d37b_${i}`,
          threadId,
          runId,
          ordinal: 0,
          status: "completed",
          title: null,
          startedAt: ts(tBase + 300),
          completedAt: ts(tBase + 500),
          updatedAt: ts(tBase + 500),
          type: "assistant_message",
          phase: "final_answer",
          messageId: `msg_d37b_${i}`,
          text: `Seeded assistant reply ${i}`,
          streaming: false,
        },
      }),
    );
    lines.push(
      JSON.stringify({
        v: 1,
        seq: ++seq,
        at: ts(tBase + 600),
        type: "run.finished",
        runId,
        outcome: "completed",
      }),
    );
  }
  const card = {
    id: threadId,
    kind: "user",
    title: "D37b Twenty Turn Restart Thread",
    projectId: null,
    botId: null,
    parent: null,
    engine,
    effectiveCwd: project,
    engineRef: null,
    status: "idle",
    needsYou: null,
    createdAt: ts(0),
    latestUserMessageAt: ts(40_000),
    latestAnswerExcerpt: "Seeded assistant reply 20",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    lastActivityAt: ts(40_600),
    latestRunCompletedAt: ts(40_600),
    latestRunOutcome: "completed",
    updatedAt: ts(40_600),
    epoch,
    appliedSeq: seq,
    cardSeq: 1,
  };
  lines.push(
    JSON.stringify({
      v: 1,
      seq: ++seq,
      at: ts(40_700),
      type: "checkpoint",
      card: { ...card, appliedSeq: seq },
      fold: {
        activeRunId: null,
        activeRunInputIds: [],
        activeRunReachedEngine: false,
        queuedInputs: [],
        heldInputs: [],
        openRequests: [],
        runningChildIds: [],
        lastRunOutcome: "completed",
        counters: { inputs: 20, runs: 20, items: 20 },
        nativeAgentsFrom: 1,
      },
    }),
  );
  writeFileSync(join(tDir, "goat.jsonl"), lines.join("\n") + "\n", "utf8");
  writeFileSync(
    join(tDir, "card.json"),
    JSON.stringify({
      v: 1,
      card: { ...card, appliedSeq: seq },
      fold: {
        activeRunId: null,
        activeRunInputIds: [],
        activeRunReachedEngine: false,
        queuedInputs: [],
        heldInputs: [],
        openRequests: [],
        runningChildIds: [],
        lastRunOutcome: "completed",
        counters: { inputs: 20, runs: 20, items: 20 },
        nativeAgentsFrom: 1,
      },
    }),
    "utf8",
  );
}

test("D37b first send within 2s after host restart (5 restarts, plus 20-turn thread open)", async ({ page }) => {
  test.skip(!process.env.GOAT2_ACC_RUN_D37B, "Proof run triggered via GOAT2_ACC_RUN_D37B=1");
  let host: ManagedHost | null = null;
  const project = createGitProject("D37b-repo");
  const seededId = "thr_d37b_twenty_turns";
  const results: Array<{
    restart: number;
    sinceHostReadyMs: number;
    uiToAcceptMs: number;
    uiToBubbleMs: number;
    sendPathTotalMs: number | null;
    lockWaitMs: number | null;
    lockHolder: string | null;
    lockHoldMs: number | null;
  }> = [];

  try {
    host = await startRealHost("D37b", {
      extraEnv: {
        GOAT2_LOG: "goat2_host=info,send_path=debug,goat2_host::send_trace=debug,goat2_engine_codex=info,warn",
      },
      seedDataDir: (dataDir) => {
        seedTwentyTurns({ dataDir } as ManagedHost, seededId, project);
      },
    });

    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");

    // Start one live Codex thread first so the host has active threads + provider catalog + fleet update probes.
    await sendComposerMessage(page, "Reply with exactly: D37B_INIT_OK");
    await waitForTimelineText(page, "D37B_INIT_OK", 90_000);
    await waitForRunToFinish(page);
    const liveThreadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(liveThreadId).toBeTruthy();

    // Also test opening the 20-turn seeded thread and sending within 2s (memory_turn_receipt load).
    const openRowById = async (id: string) => {
      const row = page.locator(`[data-sidebar-row="goat2-local:${id}"][data-testid]`);
      if (!(await row.isVisible({ timeout: 3_000 }).catch(() => false))) {
        const settled = page.getByTestId("sidebar-settled-shelf-toggle");
        if ((await settled.isVisible().catch(() => false)) && (await settled.getAttribute("aria-expanded")) !== "true") {
          await settled.click();
        }
      }
      await expect(row).toBeVisible({ timeout: 20_000 });
      await row.click();
      await expect(page.locator(`[data-timeline="${id}"]`)).toBeVisible({ timeout: 20_000 });
    };

    // 5 consecutive restarts: on restarts 1-4 send on liveThreadId immediately after reconnect; on restart 5 open 20-turn thread and send within 2s!
    for (let r = 1; r <= 5; r++) {
      const entriesBefore = readSendPathEntries(host).length;
      const targetId = r === 5 ? seededId : liveThreadId!;
      await host.restart();
      const hostReadyAt = Date.now();

      await openThreadsMode(page, host);
      await openRowById(targetId);

      const box = composerTextbox(page);
      await expect(box).toBeVisible({ timeout: 15_000 });
      await box.click();
      const marker = `D37B_R${r}_MARK`;
      await box.fill(`Reply with exactly: ${marker}`);

      const sendAt = Date.now();
      const sinceHostReadyMs = sendAt - hostReadyAt;
      await box.press("Enter");

      let uiToBubbleMs = -1;
      let uiToAcceptMs = -1;
      const logPath = join(host.dataDir, "threads", targetId, "goat.jsonl");
      const deadline = sendAt + 30_000;
      while (Date.now() < deadline && (uiToBubbleMs < 0 || uiToAcceptMs < 0)) {
        if (uiToBubbleMs < 0) {
          const vis = await page
            .locator('[data-timeline] [data-timeline-row-kind="message"][data-message-role="user"]')
            .filter({ hasText: marker })
            .first()
            .isVisible()
            .catch(() => false);
          if (vis) uiToBubbleMs = Date.now() - sendAt;
        }
        if (uiToAcceptMs < 0 && existsSync(logPath)) {
          const txt = readFileSync(logPath, "utf8");
          if (txt.includes(marker) && txt.includes("input.accepted")) {
            uiToAcceptMs = Date.now() - sendAt;
          }
        }
        if (uiToBubbleMs < 0 || uiToAcceptMs < 0) await page.waitForTimeout(15);
      }

      // Wait briefly for send_path log entry to flush to logs/host.jsonl.
      let newEntry: SendPathEntry | null = null;
      const logDeadline = Date.now() + 5_000;
      while (Date.now() < logDeadline) {
        const all = readSendPathEntries(host);
        if (all.length > entriesBefore) {
          newEntry = all[all.length - 1] ?? null;
          break;
        }
        await page.waitForTimeout(25);
      }

      results.push({
        restart: r,
        sinceHostReadyMs,
        uiToAcceptMs,
        uiToBubbleMs,
        sendPathTotalMs: newEntry ? Number((newEntry.elapsedUs / 1000).toFixed(2)) : null,
        lockWaitMs: newEntry ? Number((newEntry.lockWaitUs / 1000).toFixed(2)) : null,
        lockHolder: newEntry?.lockHolder ?? null,
        lockHoldMs: newEntry?.lockHoldMs ?? null,
      });

      await waitForRunToFinish(page, 90_000);
    }

    console.log(`D37B_PROOF_RESULTS=${JSON.stringify(results)}`);
    if (process.env.GOAT2_ACC_D37B_ASSERT_FIXED === "1") {
      const slow = results.filter(
        (r) => (r.sendPathTotalMs ?? 99999) > 500 || (r.lockWaitMs ?? 99999) > 500 || r.uiToAcceptMs > 1000,
      );
      expect(slow, `Slow post-restart sends: ${JSON.stringify(slow)}`).toEqual([]);
    }
  } catch (err) {
    console.log(`D37B_PROOF_RESULTS_ON_ERR=${JSON.stringify(results)}`);
    await saveFailureArtifacts(page, host, "D37b", `${String(err)}\nresults=${JSON.stringify(results)}`);
    throw err;
  } finally {
    await host?.stop();
  }
});
