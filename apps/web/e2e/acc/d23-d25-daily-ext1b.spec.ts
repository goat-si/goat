import { expect, test, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  addProjectViaUi,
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

test.setTimeout(240_000);

async function prepare(page: Page, host: ManagedHost, project: string) {
  await openThreadsMode(page, host);
  await addProjectViaUi(page, project);
  await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");
}

test("D23 chosen base, done and reopen, and worktree retention on deletion", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D23");
    const project = createGitProject("D23");
    const git = (...args: string[]) => execFileSync("git", args, { cwd: project, stdio: "ignore" });
    git("checkout", "-b", "feature-base");
    writeFileSync(join(project, "d23-base-marker.txt"), "D23_BASE_MARKER\n");
    git("add", "d23-base-marker.txt");
    git("commit", "-m", "Add base marker");
    git("checkout", "main");
    await prepare(page, host, project);
    const toolbar = page.locator("[data-new-thread-toolbar]");
    await toolbar.locator("[data-composer-context-control]").filter({ hasText: /Local|New worktree/ }).first().click();
    await page.getByRole("menuitemradio", { name: "New worktree" }).click();
    await toolbar.getByRole("combobox", { name: /^Branch:/ }).click();
    await page.getByRole("option", { name: /feature-base/ }).first().click();
    await expect(toolbar.getByRole("combobox", { name: /feature-base/ })).toBeVisible();
    await sendComposerMessage(page, "Read d23-base-marker.txt and reply with its exact contents.");
    await waitForTimelineText(page, "D23_BASE_MARKER");
    await waitForRunToFinish(page);
    const id = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(id).toBeTruthy();
    const cardPath = join(host.dataDir, "threads", id!, "card.json");
    let workspace: { worktreePath?: string; baseRef?: string; managed?: boolean } | undefined;
    await expect.poll(() => {
      if (!existsSync(cardPath)) return null;
      workspace = JSON.parse(readFileSync(cardPath, "utf8")).card.workspace;
      return workspace?.worktreePath ?? null;
    }).not.toBeNull();
    expect(workspace?.managed).toBe(true);
    expect(workspace?.baseRef).toBe("feature-base");
    const worktree = workspace!.worktreePath!;
    expect(readFileSync(join(worktree, "d23-base-marker.txt"), "utf8")).toContain("D23_BASE_MARKER");
    const row = page.locator(`[data-sidebar-row="goat2-local:${id}"][data-testid]`);
    await row.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Mark done", exact: true }).click();
    const settled = page.getByTestId("sidebar-settled-shelf-toggle");
    await expect(settled).toBeVisible();
    if (await settled.getAttribute("aria-expanded") !== "true") await settled.click();
    await expect(row).toBeVisible();
    await row.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Reopen", exact: true }).click();
    await expect(row).toBeVisible();
    await row.click({ button: "right" });
    await page.getByRole("menuitem", { name: /^(Delete|Delete thread)$/ }).click();
    await page.getByRole("alertdialog").getByRole("button", { name: "Confirm" }).click();
    await expect(row).toHaveCount(0);
    // cleanup_run.rs protects an unowned worktree for its first hour, even on delete.
    expect(existsSync(worktree)).toBe(true);
    const listing = execFileSync("git", ["worktree", "list", "--porcelain"], { cwd: project, encoding: "utf8" });
    expect(listing).toContain(`worktree ${worktree}`);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D23", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});

test("D24 delegated task appears in previous agents", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D24");
    await prepare(page, host, createGitProject("D24"));
    await sendComposerMessage(page, 'Call GOAT MCP goat_task_create with {"task":"Reply with CHILD_D24_OK","title":"ACC_D24_TASK","mode":"async"}. End your turn. When the task completion wakes you, reply exactly PARENT_D24_WOKE.');
    const panel = page.locator("[data-thread-details-panel]");
    if (!(await panel.isVisible())) await page.getByRole("button", { name: "Toggle thread details panel" }).click();
    const lineage = panel.locator("[data-thread-relationships-panel]");
    const previous = lineage.locator("[data-lineage-previous-toggle]");
    await expect(previous).toBeVisible({ timeout: 120_000 });
    await previous.click();
    await expect(lineage.locator("[data-lineage-previous-agent]").filter({ hasText: "ACC_D24_TASK" })).toBeVisible();
    await waitForTimelineText(page, "PARENT_D24_WOKE");
    await waitForRunToFinish(page);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D24", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});

function seedProject(dataDir: string, projectId: string, cwd: string, title = "demo-repo") {
  const now = new Date().toISOString();
  writeFileSync(
    join(dataDir, "projects.json"),
    JSON.stringify(
      {
        version: 1,
        projects: [
          {
            id: projectId,
            title,
            workspaceRoot: cwd,
            defaultModelSelection: null,
            autoPull: false,
            scripts: [],
            createdAt: now,
            updatedAt: now,
            deletedAt: null,
          },
        ],
        receipts: [],
      },
      null,
      2,
    ),
  );
}

function seedThreadLog(
  dataDir: string,
  threadId: string,
  opts: {
    projectId: string;
    cwd: string;
    title: string;
    turns: number;
    launchedBy?: {
      kind: "launch";
      threadId: string;
      environmentId: null;
      environmentLabel: null;
      threadTitle: string;
      via: "thread_launch";
    };
  },
) {
  const dir = join(dataDir, "threads", threadId);
  mkdirSync(dir, { recursive: true });
  const baseMs = Date.now() - (opts.turns + 10) * 1000;
  const iso = (offsetSec: number) => new Date(baseMs + offsetSec * 1000).toISOString();
  const epoch = randomUUID();
  const lines: string[] = [JSON.stringify({ v: 1, epoch })];
  let seq = 1;
  lines.push(
    JSON.stringify({
      v: 1,
      seq: seq++,
      at: iso(0),
      type: "thread.created",
      kind: "user",
      title: opts.title,
      projectId: opts.projectId,
      botId: null,
      parent: null,
      ...(opts.launchedBy ? { launchedBy: opts.launchedBy } : {}),
      engine: {
        providerInstanceId: "codex",
        modelSelection: {
          instanceId: "codex",
          model: "gpt-6.1-terra",
          options: [{ id: "reasoningEffort", value: "low" }],
        },
        runtimeMode: "full-access",
        cwd: opts.cwd,
      },
      followUpMode: "steer",
    }),
  );
  for (let i = 1; i <= opts.turns; i++) {
    const tag = String(i).padStart(3, "0");
    const inputId = `in_${threadId}_${tag}`;
    const runId = `run_${threadId}_${tag}`;
    const at = iso(i);
    lines.push(
      JSON.stringify({
        v: 1,
        seq: seq++,
        at,
        type: "input.accepted",
        inputId,
        from: { kind: "user" },
        mode: "steer",
        text: `ACC_PROMPT_${tag}`,
        clientRequestId: `req_${threadId}_${tag}`,
        startsRun: true,
      }),
    );
    lines.push(
      JSON.stringify({
        v: 1,
        seq: seq++,
        at,
        type: "run.started",
        runId,
        inputIds: [inputId],
        generation: 1,
        engineRef: null,
      }),
    );
    lines.push(
      JSON.stringify({
        v: 1,
        seq: seq++,
        at,
        type: "item.completed",
        runId,
        item: {
          id: `msg_${threadId}_${tag}`,
          threadId,
          runId,
          providerThreadId: null,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: 0,
          status: "completed",
          title: null,
          startedAt: at,
          completedAt: at,
          updatedAt: at,
          type: "assistant_message",
          phase: "final_answer",
          messageId: `msg_${threadId}_${tag}`,
          text: `ACC_REPLY_${tag}`,
          streaming: false,
        },
        engineLocator: null,
      }),
    );
    lines.push(
      JSON.stringify({
        v: 1,
        seq: seq++,
        at,
        type: "run.finished",
        runId,
        outcome: "completed",
      }),
    );
    const appliedSeq = seq;
    lines.push(
      JSON.stringify({
        v: 1,
        seq: seq++,
        at,
        type: "checkpoint",
        card: {
          id: threadId,
          kind: "user",
          title: opts.title,
          projectId: opts.projectId,
          botId: null,
          parent: null,
          ...(opts.launchedBy ? { launchedBy: opts.launchedBy } : {}),
          engine: {
            providerInstanceId: "codex",
            modelSelection: {
              instanceId: "codex",
              model: "gpt-6.1-terra",
              options: [{ id: "reasoningEffort", value: "low" }],
            },
            runtimeMode: "full-access",
            cwd: opts.cwd,
          },
          engineRef: null,
          status: "idle",
          needsYou: null,
          createdAt: iso(0),
          latestUserMessageAt: at,
          latestAnswerExcerpt: `ACC_REPLY_${tag}`,
          children: { running: 0, total: 0 },
          followUpMode: "steer",
          archivedAt: null,
          lastActivityAt: at,
          latestRunCompletedAt: at,
          latestRunOutcome: "completed",
          updatedAt: at,
          epoch,
          appliedSeq,
          cardSeq: i,
        },
        fold: {
          activeRunId: null,
          activeRunInputIds: [],
          activeRunReachedEngine: false,
          queuedInputs: [],
          heldInputs: [],
          openRequests: [],
          runningChildIds: [],
          lastRunOutcome: "completed",
          counters: { inputs: i, runs: i, items: i },
          nativeAgentsFrom: 1,
        },
      }),
    );
  }
  writeFileSync(join(dir, "goat.jsonl"), lines.join("\n") + "\n");
}

async function revealRow(page: Page, threadId: string) {
  const row = page.locator(`[data-sidebar-row="goat2-local:${threadId}"]`);
  if (!(await row.isVisible().catch(() => false))) {
    const settled = page.getByTestId("sidebar-settled-shelf-toggle");
    if (await settled.isVisible().catch(() => false) && (await settled.getAttribute("aria-expanded")) !== "true") {
      await settled.click();
    }
  }
  await expect(row).toBeVisible({ timeout: 20_000 });
  return row;
}

async function setSidebarLayout(page: Page, layout: "One-line" | "Two-line") {
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  const nav = page.locator("[data-settings-nav]");
  await expect(nav).toBeVisible({ timeout: 15_000 });
  await nav.getByRole("button", { name: "General", exact: true }).click();
  const combo = page.getByRole("combobox", { name: "Sidebar row layout" });
  await expect(combo).toBeVisible({ timeout: 15_000 });
  await combo.click();
  await page.getByRole("option", { name: layout, exact: true }).click();
  await expect(combo).toContainText(layout);
  await page.locator("[data-rail-threads]").click();
  await expect(page.locator("[data-thread-sidebar-header]")).toBeVisible({ timeout: 15_000 });
}

test("D24 parent with 12 launched children folds to one summary line in 1-line and 2-line layouts", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    const projectId = randomUUID();
    const parentId = "thr_d24_parent_hub";
    host = await startRealHost("D24-12", {
      seedDataDir(dataDir) {
        const project = createGitProject("D24-12");
        seedProject(dataDir, projectId, project);
        seedThreadLog(dataDir, parentId, { projectId, cwd: project, title: "D24 Parent Hub", turns: 1 });
        for (let i = 1; i <= 12; i++) {
          const n = String(i).padStart(2, "0");
          seedThreadLog(dataDir, `thr_d24_child_${n}`, {
            projectId,
            cwd: project,
            title: `D24 Child ${n}`,
            turns: 1,
            launchedBy: {
              kind: "launch",
              threadId: parentId,
              environmentId: null,
              environmentLabel: null,
              threadTitle: "D24 Parent Hub",
              via: "thread_launch",
            },
          });
        }
      },
    });
    await openThreadsMode(page, host);
    const parentRow = await revealRow(page, parentId);
    // Parent row itself must have no expand/collapse chevron button (Snooze menu trigger is unrelated).
    await expect(parentRow.locator('button[aria-expanded]:not([aria-label="Snooze thread"])')).toHaveCount(0);
    const group = page.locator(`[data-launch-group="goat2-local:${parentId}"]`);
    await expect(group).toHaveCount(1);
    await expect(group).toBeVisible();
    const summaryBtn = group.locator(":scope > button");
    await expect(summaryBtn).toContainText(/12 threads/i);
    await expect(summaryBtn).toHaveAttribute("aria-expanded", "false");
    await summaryBtn.click();
    await expect(summaryBtn).toHaveAttribute("aria-expanded", "true");
    const childList = group.locator('ul[aria-label="Launched threads"]');
    await expect(childList).toBeVisible();
    const moreBtn = childList.getByRole("button", { name: /^\+\d+ more$/ });
    if (await moreBtn.isVisible().catch(() => false)) {
      await moreBtn.click();
    }
    await expect(childList.locator("[data-sidebar-row]")).toHaveCount(12);

    // Check both One-line and Two-line layouts render child rows cleanly.
    await setSidebarLayout(page, "One-line");
    await revealRow(page, parentId);
    const summaryOne = page.locator(`[data-launch-group="goat2-local:${parentId}"] > button`);
    if ((await summaryOne.getAttribute("aria-expanded")) !== "true") await summaryOne.click();
    const listOne = page.locator(`[data-launch-group="goat2-local:${parentId}"] ul[aria-label="Launched threads"]`);
    await expect(listOne.locator("[data-sidebar-row]").first()).toBeVisible();

    await setSidebarLayout(page, "Two-line");
    await revealRow(page, parentId);
    const summaryTwo = page.locator(`[data-launch-group="goat2-local:${parentId}"] > button`);
    if ((await summaryTwo.getAttribute("aria-expanded")) !== "true") await summaryTwo.click();
    const listTwo = page.locator(`[data-launch-group="goat2-local:${parentId}"] ul[aria-label="Launched threads"]`);
    await expect(listTwo.locator("[data-sidebar-row]").first()).toBeVisible();
  } catch (err) {
    await saveFailureArtifacts(page, host, "D24-12", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});

test("D25 200-turn thread loads history, paginates earlier turns, and accepts a new message", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    const projectId = randomUUID();
    const threadId = "thr_d25_long_history";
    host = await startRealHost("D25", {
      seedDataDir(dataDir) {
        const project = createGitProject("D25");
        seedProject(dataDir, projectId, project);
        seedThreadLog(dataDir, threadId, { projectId, cwd: project, title: "D25 Long Thread", turns: 200 });
      },
    });
    await openThreadsMode(page, host);
    const row = await revealRow(page, threadId);
    await row.click();
    const timeline = page.locator(`[data-timeline="${threadId}"]`);
    await expect(timeline).toBeVisible({ timeout: 20_000 });
    await expect(timeline.locator('[data-message-role="assistant"]').filter({ hasText: "ACC_REPLY_200" }).last()).toBeVisible({ timeout: 30_000 });

    // Record earliest turn currently loaded in DOM before scrolling to top.
    const extractMinTurn = async () =>
      timeline.evaluate((el) => {
        const matches = (el.textContent ?? "").match(/ACC_REPLY_(\d{3})/g) ?? [];
        const nums = matches.map((m) => Number(m.slice("ACC_REPLY_".length)));
        return nums.length ? Math.min(...nums) : 999;
      });
    const beforeMin = await extractMinTurn();
    expect(beforeMin).toBeLessThanOrEqual(200);
    expect(beforeMin).toBeGreaterThan(1);

    // Scroll timeline to top and load earlier turns.
    const scrollToTop = async () => {
      await timeline.evaluate((el) => {
        const scroller = el.querySelector<HTMLElement>(".messages-timeline-scroll") ?? el;
        scroller.scrollTop = 0;
        scroller.dispatchEvent(new Event("scroll", { bubbles: true }));
      });
    };
    await scrollToTop();
    const loadBtn = timeline.getByRole("button", { name: "Load earlier turns" });
    await expect(loadBtn).toBeVisible({ timeout: 15_000 });
    await loadBtn.click();
    await expect.poll(extractMinTurn, { timeout: 20_000 }).toBeLessThan(beforeMin);

    // Timeline must not go blank after loading earlier turns.
    const visibleMessages = await timeline.locator('[data-timeline-row-kind="message"]').count();
    expect(visibleMessages).toBeGreaterThan(0);

    // Send a new message on the 200-turn thread and verify real Codex replies.
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");
    await sendComposerMessage(page, "Reply with exactly: ACC_D25_TURN_201");
    await waitForTimelineText(page, "ACC_D25_TURN_201", 90_000);
    await waitForRunToFinish(page);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D25", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});
