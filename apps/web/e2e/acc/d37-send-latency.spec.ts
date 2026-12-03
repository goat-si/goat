import { expect, test, type Page } from "@playwright/test";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import {
  addProjectViaUi,
  composerTextbox,
  createGitProject,
  openThreadsMode,
  saveFailureArtifacts,
  selectModelAndEffort,
  startRealHost,
  waitForRunToFinish,
  type ManagedHost,
} from "./harness";

test.setTimeout(480_000);

interface SendMeasurement {
  label: string;
  driver: "ui-send";
  acceptWallMs: number;
  acceptAtDeltaMs: number | null;
  bubbleMs: number;
  bubbleWhere: "timeline" | "queue-drawer" | "missing";
  wsStayedOpen: boolean;
  concurrentGitStatusMs: number | null;
  slowHostLogTail?: string;
}

async function openProbeWs(host: ManagedHost) {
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
  let everClosed = false;
  const listeners = new Set<(f: Record<string, unknown>) => void>();
  await new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("probe WS open timeout")), 15_000);
    ws.addEventListener("open", () => {
      clearTimeout(timer);
      resolve();
    });
    ws.addEventListener("error", () => {
      clearTimeout(timer);
      reject(new Error("probe WS error"));
    });
  });
  ws.addEventListener("close", () => {
    everClosed = true;
  });
  ws.addEventListener("message", (ev) => {
    try {
      const parsed = JSON.parse(String(ev.data)) as Record<string, unknown>;
      for (const cb of listeners) cb(parsed);
    } catch {
      /* ignore */
    }
  });

  let seq = 0;
  async function probeGitStatus(cwd: string): Promise<number> {
    const reqId = `d37-git-${++seq}`;
    const t0 = Date.now();
    ws.send(JSON.stringify({ type: "git_status", reqId, clientRequestId: `${reqId}-${t0}`, cwd }));
    return await new Promise<number>((resolve) => {
      const timer = setTimeout(() => {
        listeners.delete(onFrame);
        resolve(Date.now() - t0);
      }, 15_000);
      const onFrame = (f: Record<string, unknown>) => {
        if ((f.type === "command_result" || f.type === "error") && f.reqId === reqId) {
          clearTimeout(timer);
          listeners.delete(onFrame);
          resolve(Date.now() - t0);
        }
      };
      listeners.add(onFrame);
    });
  }

  return {
    isOpen: () => ws.readyState === WebSocket.OPEN && !everClosed,
    probeGitStatus,
    close: () => {
      try {
        ws.close();
      } catch {
        /* ignore */
      }
    },
  };
}

function findAcceptedLine(
  host: ManagedHost,
  threadId: string,
  marker: string,
): { at: string | null } | null {
  const logPath = join(host.dataDir, "threads", threadId, "goat.jsonl");
  if (!existsSync(logPath)) return null;
  const content = readFileSync(logPath, "utf8");
  if (!content.includes(marker)) return null;
  const lines = content.split(/\r?\n/);
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i];
    if (!line || !line.includes("input.accepted") || !line.includes(marker)) continue;
    try {
      const parsed = JSON.parse(line) as { type?: string; at?: string; text?: string };
      if (parsed.type === "input.accepted" && typeof parsed.text === "string" && parsed.text.includes(marker)) {
        return { at: typeof parsed.at === "string" ? parsed.at : null };
      }
    } catch {
      /* partial line while writing */
    }
  }
  return null;
}

async function measureUiSend(
  page: Page,
  host: ManagedHost,
  probe: Awaited<ReturnType<typeof openProbeWs>>,
  project: string,
  knownThreadId: string | null,
  label: string,
  marker: string,
  prompt: string,
): Promise<{ measurement: SendMeasurement; threadId: string }> {
  const box = composerTextbox(page);
  await expect(box).toBeVisible({ timeout: 15_000 });
  await box.click();
  await box.fill(prompt);

  const t0 = Date.now();
  await box.press("Enter");

  let threadId = knownThreadId;
  let acceptWallMs = -1;
  let acceptAtDeltaMs: number | null = null;
  let bubbleMs = -1;
  let bubbleWhere: "timeline" | "queue-drawer" | "missing" = "missing";
  let gitProbePromise: Promise<number> | null = null;

  const deadline = t0 + 45_000;
  while (Date.now() < deadline && (acceptWallMs < 0 || bubbleMs < 0)) {
    if (!threadId) {
      threadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline").catch(() => null);
    }
    if (acceptWallMs < 0 && threadId) {
      const found = findAcceptedLine(host, threadId, marker);
      if (found) {
        acceptWallMs = Date.now() - t0;
        if (found.at) {
          const parsedAt = Date.parse(found.at);
          if (!Number.isNaN(parsedAt)) acceptAtDeltaMs = parsedAt - t0;
        }
      }
    }
    if (bubbleMs < 0) {
      const inTimeline = await page
        .locator('[data-timeline] [data-timeline-row-kind="message"][data-message-role="user"]')
        .filter({ hasText: marker })
        .first()
        .isVisible()
        .catch(() => false);
      if (inTimeline) {
        bubbleMs = Date.now() - t0;
        bubbleWhere = "timeline";
      } else {
        const inQueue = await page
          .locator("[data-chat-composer-top-drawer]")
          .filter({ hasText: marker })
          .first()
          .isVisible()
          .catch(() => false);
        if (inQueue) {
          bubbleMs = Date.now() - t0;
          bubbleWhere = "queue-drawer";
        }
      }
    }
    if (acceptWallMs < 0 && !gitProbePromise && Date.now() - t0 > 350) {
      gitProbePromise = probe.probeGitStatus(project);
    }
    if (acceptWallMs < 0 || bubbleMs < 0) {
      await page.waitForTimeout(20);
    }
  }

  const concurrentGitStatusMs = gitProbePromise ? await gitProbePromise : null;
  if (!threadId) {
    threadId = (await page.locator("[data-timeline]").first().getAttribute("data-timeline")) ?? "";
  }
  const measurement: SendMeasurement = {
    label,
    driver: "ui-send",
    acceptWallMs,
    acceptAtDeltaMs,
    bubbleMs,
    bubbleWhere,
    wsStayedOpen: probe.isOpen(),
    concurrentGitStatusMs,
    ...(acceptWallMs > 500 || acceptWallMs < 0 ? { slowHostLogTail: host.readHostLogTail(35) } : {}),
  };
  return { measurement, threadId };
}

test("D37 send latency across idle gaps (1s, 5s, 15s) and mid-run steer (including 30s+ run)", async ({ page }) => {
  let host: ManagedHost | null = null;
  let probe: Awaited<ReturnType<typeof openProbeWs>> | null = null;
  const rows: SendMeasurement[] = [];
  try {
    host = await startRealHost("D37", {
      extraEnv: {
        GOAT2_LOG: "goat2_host=info,goat2_host::send_trace=debug,goat2_engine_codex=info,warn",
      },
    });
    const project = createGitProject("D37");
    probe = await openProbeWs(host);

    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");

    const stopBtn = page.getByRole("button", { name: "Stop", exact: true });

    // (a) First send in a new thread
    const resA = await measureUiSend(
      page,
      host,
      probe,
      project,
      null,
      "a_first",
      "D37_A_MARK",
      "Reply with exactly: D37_A_MARK",
    );
    rows.push(resA.measurement);
    const threadId = resA.threadId;
    expect(threadId).toBeTruthy();
    await waitForRunToFinish(page, 90_000);

    // (b) 5 repetitions of follow-up sent 1s after previous run finished
    for (let i = 1; i <= 5; i++) {
      await page.waitForTimeout(1_000);
      const marker = `D37_B${i}_MARK`;
      const res = await measureUiSend(
        page,
        host,
        probe,
        project,
        threadId,
        `b${i}_after_1s`,
        marker,
        `Reply with exactly: ${marker}`,
      );
      rows.push(res.measurement);
      await waitForRunToFinish(page, 90_000);
    }

    // (c) Follow-up sent 5s after previous run finished
    await page.waitForTimeout(5_000);
    const resC = await measureUiSend(
      page,
      host,
      probe,
      project,
      threadId,
      "c_after_5s",
      "D37_C_MARK",
      "Reply with exactly: D37_C_MARK",
    );
    rows.push(resC.measurement);
    await waitForRunToFinish(page, 90_000);

    // (d) Follow-up sent 15s after previous run finished
    await page.waitForTimeout(15_000);
    const resD = await measureUiSend(
      page,
      host,
      probe,
      project,
      threadId,
      "d_after_15s",
      "D37_D_MARK",
      "Reply with exactly: D37_D_MARK",
    );
    rows.push(resD.measurement);
    await waitForRunToFinish(page, 90_000);

    // (e) 5 repetitions of send DURING a running turn (steer)
    for (let i = 1; i <= 5; i++) {
      const box = composerTextbox(page);
      await box.click();
      await box.fill(`Run sleep 6 in a shell command, then reply D37_E${i}_RUN_DONE.`);
      await box.press("Enter");
      await expect(stopBtn).toBeVisible({ timeout: 25_000 });
      await page.waitForTimeout(1_500);
      const marker = `D37_E${i}_STEER`;
      const res = await measureUiSend(
        page,
        host,
        probe,
        project,
        threadId,
        `e${i}_during_run`,
        marker,
        `${marker}: acknowledge once done.`,
      );
      rows.push(res.measurement);
      await waitForRunToFinish(page, 120_000);
    }

    // (f) Two sends 20s apart while a run of at least 30s is in flight
    const boxF = composerTextbox(page);
    await boxF.click();
    await boxF.fill("Run the exact shell command: sleep 35 && echo D37_F_SLEEP_DONE, then reply D37_F_RUN_DONE.");
    await boxF.press("Enter");
    await expect(stopBtn).toBeVisible({ timeout: 25_000 });
    await page.waitForTimeout(3_000);

    const resF1 = await measureUiSend(
      page,
      host,
      probe,
      project,
      threadId,
      "f1_during_35s_run_t3s",
      "D37_F1_STEER",
      "D37_F1_STEER: note F1 while sleeping.",
    );
    rows.push(resF1.measurement);

    await page.waitForTimeout(20_000);
    const stillRunningAtF2 = await stopBtn.isVisible().catch(() => false);
    const resF2 = await measureUiSend(
      page,
      host,
      probe,
      project,
      threadId,
      stillRunningAtF2 ? "f2_during_35s_run_t23s" : "f2_run_already_ended",
      "D37_F2_STEER",
      "D37_F2_STEER: note F2 20s after F1.",
    );
    rows.push(resF2.measurement);
    await waitForRunToFinish(page, 120_000);

    console.log(`D37_TABLE=${JSON.stringify(rows.map(({ slowHostLogTail: _t, ...r }) => r))}`);
    const slow = rows.filter((r) => r.acceptWallMs < 0 || r.acceptWallMs > 500);
    if (slow.length > 0) {
      for (const s of slow) {
        console.log(`D37_SLOW_DETAIL_${s.label}=${JSON.stringify(s)}`);
      }
      throw new Error(
        `D37 slow accepts (>500ms): ${slow.map((s) => `${s.label}=${s.acceptWallMs}ms(bubble=${s.bubbleMs}ms,git=${s.concurrentGitStatusMs}ms,wsOpen=${s.wsStayedOpen})`).join(", ")}`,
      );
    }
    expect(stillRunningAtF2).toBe(true);
  } catch (err) {
    console.log(`D37_TABLE_ON_ERR=${JSON.stringify(rows.map(({ slowHostLogTail: _t, ...r }) => r))}`);
    await saveFailureArtifacts(page, host, "D37", `${String(err)}\nrows=${JSON.stringify(rows)}`);
    throw err;
  } finally {
    probe?.close();
    await host?.stop();
  }
});
