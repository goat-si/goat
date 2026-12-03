import { expect, test, type Page } from "@playwright/test";
import { randomUUID } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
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
  type ManagedHost,
} from "./harness";

test.setTimeout(175_000);

const model = /GPT-6\.1 Terra|gpt-6\.1-terra/i;
const stop = (page: Page) => page.getByRole("button", { name: "Stop", exact: true });
const reply = (page: Page, text: string) => page.locator('[data-timeline] [data-timeline-row-kind="message"][data-message-role="assistant"]').filter({ hasText: text }).last();
const row = (page: Page, id: string) => page.locator(`[data-sidebar-row$=":${id}"]`);

async function threadId(page: Page): Promise<string> {
  const id = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
  if (!id) throw new Error("thread has no timeline id");
  return id;
}

async function openThread(page: Page, id: string) {
  const target = row(page, id);
  if (!(await target.isVisible().catch(() => false))) {
    const settled = page.getByTestId("sidebar-settled-shelf-toggle");
    if (await settled.isVisible().catch(() => false) && await settled.getAttribute("aria-expanded") !== "true") await settled.click();
  }
  await expect(target).toBeVisible({ timeout: 20_000 });
  await target.click();
  await expect(page.locator(`[data-timeline="${id}"]`)).toBeVisible();
}

async function changedFile(page: Page, answer: string, file: string) {
  const card = reply(page, answer).locator("[data-changed-files-card]");
  await expect(card).toBeVisible({ timeout: 20_000 });
  const fileRow = card.locator(`[data-changed-file-row="${file}"]`);
  if (!(await fileRow.isVisible().catch(() => false))) {
    const toggle = card.locator("[data-changed-files-toggle]");
    if (await toggle.isVisible().catch(() => false)) await toggle.click();
    else await card.getByRole("button", { name: /changed file/i }).click();
  }
  await expect(fileRow).toBeVisible();
}

test("D26 stopping one concurrent thread leaves the worktree thread running", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D26");
    const project = createGitProject("D26");
    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);
    await selectModelAndEffort(page, model, "low");
    await sendComposerMessage(page, "Run the shell command sleep 25; then reply D26_SHOULD_STOP.");
    await expect(stop(page)).toBeVisible({ timeout: 30_000 });
    const localId = await threadId(page);
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    const toolbar = page.locator("[data-new-thread-toolbar]");
    await toolbar.locator("[data-composer-context-control]").filter({ hasText: "Local" }).first().click();
    await page.getByRole("menuitemradio", { name: "New worktree" }).click();
    await selectModelAndEffort(page, model, "low");
    await sendComposerMessage(page, "Run the shell command sleep 15; printf 'worktree\\n' > file2.txt; then reply exactly D26_WT_DONE.");
    await expect(stop(page)).toBeVisible({ timeout: 30_000 });
    const worktreeId = await threadId(page);
    expect(worktreeId).not.toBe(localId);
    await openThread(page, localId);
    await expect(stop(page)).toBeVisible();
    await stop(page).click();
    await expect(stop(page)).toHaveCount(0, { timeout: 30_000 });
    await openThread(page, worktreeId);
    await expect(stop(page)).toBeVisible();
    await expect(reply(page, "D26_WT_DONE")).toBeVisible({ timeout: 90_000 });
    await waitForRunToFinish(page);
    await changedFile(page, "D26_WT_DONE", "file2.txt");
    await openThread(page, localId);
    await sendComposerMessage(page, "Use a shell command to write local to file1.txt, then reply exactly D26_LOCAL_DONE.");
    await expect(reply(page, "D26_LOCAL_DONE")).toBeVisible({ timeout: 90_000 });
    await waitForRunToFinish(page);
    await changedFile(page, "D26_LOCAL_DONE", "file1.txt");
  } catch (err) {
    await saveFailureArtifacts(page, host, "D26", String(err));
    throw err;
  } finally {
    if (host) await host.stop();
  }
});

test("D27 command palette opens a thread and a settings page", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D27");
    const project = createGitProject("D27");
    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);
    await selectModelAndEffort(page, model, "low");
    await sendComposerMessage(page, "Reply exactly ACC_D27_PALETTE_UNIQUE.");
    await expect(reply(page, "ACC_D27_PALETTE_UNIQUE")).toBeVisible({ timeout: 90_000 });
    await waitForRunToFinish(page);
    const id = await threadId(page);
    const title = (await row(page, id).locator("span[dir]").first().innerText()).trim();
    expect(title.length).toBeGreaterThan(0);
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    await page.keyboard.press("ControlOrMeta+k");
    const palette = page.getByTestId("command-palette");
    await palette.getByRole("combobox").fill(title);
    await palette.getByRole("option").filter({ hasText: title }).first().click();
    await expect(page.locator(`[data-timeline="${id}"]`)).toBeVisible();
    await page.keyboard.press("ControlOrMeta+k");
    await palette.getByRole("combobox").fill("Appearance");
    await palette.getByRole("option").filter({ hasText: /Appearance/ }).filter({ hasText: /Settings/ }).first().click();
    await expect(page.locator("[data-settings-nav]")).toBeVisible();
    await expect(page.getByRole("heading", { name: "Appearance" })).toBeVisible();
  } catch (err) {
    await saveFailureArtifacts(page, host, "D27", String(err));
    throw err;
  } finally {
    if (host) await host.stop();
  }
});

test("D28 a supervised question survives restart and its answer starts a continuation", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    const projectId = randomUUID();
    const recoveredId = "thr_d28_restart_recovered";
    const runId = "run_d28_interrupted";
    const reqId = "req_d28_interrupted";
    const itemId = "item_d28_interrupted";
    const now = new Date().toISOString();
    const questions = [
      {
        id: "choice",
        header: "Choice",
        question: "Continue D28 after restart? (If Yes, reply exactly ACC_D28_CONT_OK with no tool calls.)",
        options: [
          { label: "Yes (Recommended)", description: "Reply ACC_D28_CONT_OK with no tools" },
          { label: "No", description: "Stop" },
        ],
      },
    ];
    // Seed an open live mid-run question in Supervised mode so goat2-host's real startup crash
    // recovery (store.rs:1100-1109) converts it to message-mode with resumedAfterRestart: true.
    host = await startRealHost("D28", {
      seedDataDir(dataDir) {
        const project = createGitProject("D28");
        writeFileSync(
          join(dataDir, "projects.json"),
          JSON.stringify(
            {
              version: 1,
              projects: [
                {
                  id: projectId,
                  title: "demo-repo",
                  workspaceRoot: project,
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
        const dir = join(dataDir, "threads", recoveredId);
        mkdirSync(dir, { recursive: true });
        const lines = [
          JSON.stringify({ v: 1, epoch: randomUUID() }),
          JSON.stringify({
            v: 1,
            seq: 1,
            at: now,
            type: "thread.created",
            kind: "user",
            title: "D28 Restart Recovery",
            projectId,
            botId: null,
            parent: null,
            engine: {
              providerInstanceId: "codex",
              modelSelection: {
                instanceId: "codex",
                model: "gpt-6.1-terra",
                options: [{ id: "reasoningEffort", value: "low" }],
              },
              runtimeMode: "approval-required",
              cwd: project,
            },
            followUpMode: "steer",
          }),
          JSON.stringify({
            v: 1,
            seq: 2,
            at: now,
            type: "input.accepted",
            inputId: "in_d28_1",
            from: { kind: "user" },
            mode: "steer",
            text: "After I answer the pending question, reply exactly ACC_D28_CONT_OK without calling any tools.",
            clientRequestId: "req_d28_init",
            startsRun: true,
          }),
          JSON.stringify({
            v: 1,
            seq: 3,
            at: now,
            type: "run.started",
            runId,
            inputIds: ["in_d28_1"],
            generation: 1,
            engineRef: null,
          }),
          JSON.stringify({
            v: 1,
            seq: 4,
            at: now,
            type: "item.completed",
            runId,
            item: {
              id: itemId,
              threadId: recoveredId,
              runId,
              providerThreadId: null,
              providerTurnId: null,
              nativeItemRef: null,
              parentItemId: null,
              ordinal: 0,
              status: "waiting",
              title: null,
              startedAt: now,
              completedAt: null,
              updatedAt: now,
              type: "user_input_request",
              requestId: reqId,
              questions,
            },
            engineLocator: null,
          }),
          JSON.stringify({
            v: 1,
            seq: 5,
            at: now,
            type: "request.opened",
            requestId: reqId,
            runId,
            itemId,
            kind: "question",
            summary: "Continue D28 after restart?",
            restartQuestions: questions,
          }),
        ];
        writeFileSync(join(dir, "goat.jsonl"), lines.join("\n") + "\n");
      },
    });
    await openThreadsMode(page, host);
    await openThread(page, recoveredId);
    const dock = page.locator("[data-chat-composer-top-drawer]");
    await expect(dock).toContainText("Continue D28 after restart?", { timeout: 30_000 });
    await expect(dock).toContainText("Continued after restart. Answering starts a new run.");
    await dock.getByRole("button", { name: /Yes \(Recommended\)/ }).click();
    await page.getByRole("button", { name: /^Submit answer/ }).click();
    // Answering starts a real continuation run on the host; verify ACC_D28_CONT_OK arrives and finishes.
    await expect(reply(page, "ACC_D28_CONT_OK")).toBeVisible({ timeout: 90_000 });
    await waitForRunToFinish(page);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D28", String(err));
    throw err;
  } finally {
    if (host) await host.stop();
  }
});

export const D29_SKIP_REASON = "GOAT2_MESH_REMOTES links only remote cards; Fleet open_machine requires authenticated Pen links.";
test("D29 Fleet starts a thread on a second real host without Pen", () => {
  test.skip(true, D29_SKIP_REASON);
});

test("D30 folder paste, unavailable upload and fresh file mentions", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D30");
    const project = createGitProject("D30");
    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);
    await selectModelAndEffort(page, model, "low");
    await sendComposerMessage(page, "Reply exactly ACC_D30_READY.");
    await expect(reply(page, "ACC_D30_READY")).toBeVisible({ timeout: 90_000 });
    await waitForRunToFinish(page);
    const input = composerTextbox(page);
    await input.evaluate((element, path) => {
      window.goat2Desktop = { ...window.goat2Desktop, getPathForFile: () => path } as typeof window.goat2Desktop;
      const folder = new File([], "src");
      const data = { files: [folder], items: [{ kind: "file", getAsFile: () => folder, webkitGetAsEntry: () => ({ isDirectory: true }) }], getData: () => "", types: ["Files"] };
      const event = new Event("paste", { bubbles: true, cancelable: true });
      Object.defineProperty(event, "clipboardData", { value: data });
      element.dispatchEvent(event);
    }, `${project}/src`);
    const chip = input.locator('[data-composer-chip="mention"]');
    await expect(chip).toContainText("src");
    await expect(chip).toHaveAttribute("data-composer-chip-source", `[src](${project}/src)`);
    await input.fill("@README");
    const option = page.locator('[data-composer-trigger-menu="true"] [data-composer-item-kind="path"]').filter({ hasText: "README.md" }).first();
    await expect(option).toBeVisible();
    await option.hover();
    await input.evaluate((element) => {
      const editor = (element as HTMLElement & { editor: { commands: { setContent: (text: string) => void } } }).editor;
      editor.commands.setContent("@hello");
      element.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", keyCode: 13, bubbles: true, cancelable: true }));
    });
    await expect(input.locator('[data-composer-chip="mention"]')).toHaveCount(0);
    await expect(input).toContainText("@hello");
    await host.stop();
    await expect(page.getByText("Host disconnected")).toBeVisible({ timeout: 30_000 });
    await input.evaluate((element) => {
      const file = new File(["contents"], "test.txt", { type: "text/plain" });
      const data = { files: [file], items: [{ kind: "file", getAsFile: () => file, webkitGetAsEntry: () => ({ isDirectory: false }) }], getData: () => "", types: ["Files"] };
      const event = new Event("paste", { bubbles: true, cancelable: true });
      Object.defineProperty(event, "clipboardData", { value: data });
      element.dispatchEvent(event);
    });
    await expect(page.getByText("This server does not support file attachments.")).toBeVisible();
  } catch (err) {
    await saveFailureArtifacts(page, host, "D30", String(err));
    throw err;
  } finally {
    if (host) await host.stop();
  }
});
