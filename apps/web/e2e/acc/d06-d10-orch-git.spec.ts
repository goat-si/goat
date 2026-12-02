import { expect, test, type Page } from "@playwright/test";
import {
  addProjectViaUi,
  createGitProject,
  createPlainFolder,
  openThreadsMode,
  saveFailureArtifacts,
  selectModelAndEffort,
  sendComposerMessage,
  startRealHost,
  waitForRunToFinish,
  waitForTimelineText,
  type ManagedHost,
} from "./harness";

test.setTimeout(175_000);

async function prepare(page: Page, host: ManagedHost, folder: string) {
  await openThreadsMode(page, host);
  await addProjectViaUi(page, folder);
  await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");
}

async function details(page: Page) {
  const panel = page.locator("[data-thread-details-panel]");
  if (!(await panel.isVisible())) {
    await page.getByRole("button", { name: "Toggle thread details panel" }).click();
  }
  await expect(panel).toBeVisible();
  return panel;
}

async function assistantText(page: Page, text: string) {
  await waitForTimelineText(page, text, 120_000);
  await expect(page.locator('[data-timeline] [data-message-role="assistant"]').filter({ hasText: text }).last()).toBeVisible({ timeout: 120_000 });
}

test("D6 delegated task finishes and wakes its parent", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D6");
    await prepare(page, host, createGitProject("D6"));
    await sendComposerMessage(page, 'Call GOAT MCP goat_task_create with {"task":"Reply with SUB_D6_OK","title":"ACC_D6_TASK","mode":"async"}. End your turn. When the task completion wakes you, reply exactly PARENT_D6_WOKE.');
    const panel = await details(page);
    const lineage = panel.locator("[data-thread-relationships-panel]");
    await expect(lineage.locator('[data-lineage-active-agent], [data-lineage-previous-toggle]').first()).toBeVisible({ timeout: 120_000 });
    await expect(lineage.locator("[data-lineage-previous-toggle]")).toBeVisible({ timeout: 120_000 });
    await lineage.locator("[data-lineage-previous-toggle]").click();
    await expect(lineage.locator("[data-lineage-previous-agent]").filter({ hasText: "ACC_D6_TASK" })).toBeVisible();
    await assistantText(page, "PARENT_D6_WOKE");
    await waitForRunToFinish(page);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D6", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});

test("D7 launched thread appears in the sidebar and wakes its parent", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D7");
    await prepare(page, host, createGitProject("D7"));
    await sendComposerMessage(page, 'Call GOAT MCP goat_thread_launch with {"title":"ACC_D7_CHILD","message":"Reply with CHILD_D7_OK","notifyOnCompletion":true,"reportDelivery":"wake"}. End your turn. When completion wakes you, reply exactly PARENT_D7_WOKE.');
    const timeline = page.locator("[data-timeline]").first();
    await expect(timeline).toBeVisible();
    const parentId = await timeline.getAttribute("data-timeline");
    expect(parentId).toBeTruthy();
    const group = page.locator(`[data-launch-group="goat2-local:${parentId}"]`);
    await expect(group).toBeVisible({ timeout: 120_000 });
    const toggle = group.locator(":scope > button");
    await expect(toggle).toContainText(/1 thread/);
    if (await toggle.getAttribute("aria-expanded") !== "true") await toggle.click();
    const child = group.locator('[aria-label="Launched threads"] [data-sidebar-row]').filter({ hasText: "ACC_D7_CHILD" });
    await expect(child).toBeVisible({ timeout: 120_000 });
    await child.click();
    await assistantText(page, "CHILD_D7_OK");
    await waitForRunToFinish(page);
    await page.locator(`[data-sidebar-row="goat2-local:${parentId}"]`).click();
    await assistantText(page, "PARENT_D7_WOKE");
    await waitForRunToFinish(page);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D7", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});

test("D8 fork from a response retains context and leaves the original intact", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D8");
    await prepare(page, host, createGitProject("D8"));
    await sendComposerMessage(page, "Reply with exactly: ACC_D8_BASE");
    await assistantText(page, "ACC_D8_BASE");
    await waitForRunToFinish(page);
    const originalId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(originalId).toBeTruthy();
    await page.getByRole("button", { name: "Fork from this response" }).last().click();
    await page.locator('[data-turn-fork-option="same"]').click();
    await expect(page.locator("[data-timeline]").first()).not.toHaveAttribute("data-timeline", originalId!);
    await assistantText(page, "ACC_D8_BASE");
    await expect(page.locator('[data-timeline] [data-message-role="user"]').filter({ hasText: "Reply with exactly: ACC_D8_BASE" })).toBeVisible();
    await sendComposerMessage(page, "Reply with exactly: ACC_D8_FORK_CONT");
    await assistantText(page, "ACC_D8_FORK_CONT");
    await waitForRunToFinish(page);
    await page.locator(`[data-sidebar-row="goat2-local:${originalId}"]`).click();
    await assistantText(page, "ACC_D8_BASE");
    await expect(page.locator('[data-timeline] [data-message-role="assistant"]').filter({ hasText: "ACC_D8_FORK_CONT" })).toHaveCount(0);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D8", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});

test("D9 worktree details show workspace and branch", async ({ page }) => {
  let host: ManagedHost | null = null;
  const pageErrors: string[] = [];
  page.on("pageerror", (e) => pageErrors.push(e.message));
  try {
    host = await startRealHost("D9");
    await prepare(page, host, createGitProject("D9"));
    const toolbar = page.locator("[data-new-thread-toolbar]");
    const diag = await page.evaluate(() => ({
      toolbarHtml: document.querySelector("[data-new-thread-toolbar]")?.outerHTML ?? null,
      detailsHtml: document.querySelector("[data-thread-details-panel]")?.innerText ?? null,
    }));
    if (!diag.toolbarHtml || !/Local|New worktree/.test(diag.toolbarHtml)) {
      throw new Error(`NewThreadToolbar missing Local/New worktree controls: ${JSON.stringify({ ...diag, pageErrors })}`);
    }
    await toolbar.locator("[data-composer-context-control]").filter({ hasText: /Local|New worktree/ }).first().click();
    await page.getByRole("menuitemradio", { name: "New worktree" }).click();
    await expect(toolbar).toContainText("New worktree");
    await sendComposerMessage(page, "Reply with ACC_D9_WT_OK");
    await assistantText(page, "ACC_D9_WT_OK");
    await waitForRunToFinish(page);
    const panel = await details(page);
    const workspace = panel.getByRole("region", { name: "Workspace" });
    const vcs = panel.getByRole("region", { name: "Version Control" });
    await expect(workspace).toBeVisible();
    await workspace.locator('[data-composer-context-control] span.inline-flex').last().hover();
    await expect(page.getByText(/worktrees\//).first()).toBeVisible({ timeout: 30_000 });
    await expect(vcs.getByRole("combobox", { name: /^Branch: (?!Select ref)/ })).toBeVisible({ timeout: 30_000 });
    await expect(vcs).not.toContainText(/loading|select ref/i);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D9-worktree", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});

test("D9 plain folder details settle to a non-git empty state", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D9-plain");
    const folder = createPlainFolder("D9-plain");
    await prepare(page, host, folder);
    await sendComposerMessage(page, "Reply with ACC_D9_PLAIN_OK");
    await assistantText(page, "ACC_D9_PLAIN_OK");
    await waitForRunToFinish(page);
    const panel = await details(page);
    const workspace = panel.getByRole("region", { name: "Workspace" });
    const vcs = panel.getByRole("region", { name: "Version Control" });
    await expect(workspace).toBeVisible();
    await workspace.locator('[data-composer-context-control] span.inline-flex').last().hover();
    await expect(page.getByText(folder).first()).toBeVisible({ timeout: 30_000 });
    await expect(vcs).toContainText(/not a git|no (git|repository|version control)/i, { timeout: 30_000 });
    await expect(vcs).not.toContainText(/loading|select ref/i);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D9-plain", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});

test("D10 turn and branch diffs show the README edit", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D10");
    await prepare(page, host, createGitProject("D10"));
    await sendComposerMessage(page, 'Create branch acc-d10, append the line ACC_D10_EDIT to README.md, commit the edit, then reply D10_DONE.');
    await assistantText(page, "D10_DONE");
    await waitForRunToFinish(page);
    await page.getByRole("button", { name: "Toggle right panel" }).click();
    await page.getByLabel("Open a surface").getByRole("button", { name: /^Diff\b/ }).click();
    const diff = page.locator('[data-right-panel="diff"]');
    await expect(diff).toBeVisible();
    const scope = diff.getByRole("button", { name: /^Diff scope:/ });
    await scope.click();
    await page.getByRole("menuitemradio", { name: "This turn" }).click();
    await expect(diff).toContainText("README.md", { timeout: 30_000 });
    const turnReadme = diff.getByRole("button", { name: /README\.md/ }).first();
    if (await turnReadme.isVisible().catch(() => false)) await turnReadme.click();
    await expect(diff.getByText("ACC_D10_EDIT", { exact: false }).first()).toBeVisible({ timeout: 30_000 });
    await scope.click();
    await page.getByRole("menuitemradio", { name: "Branch vs base" }).click();
    await expect(scope).toHaveAttribute("aria-label", "Diff scope: Branch vs base");
    await expect(diff).toContainText("README.md", { timeout: 30_000 });
    const branchReadme = diff.getByRole("button", { name: /README\.md/ }).first();
    if (await branchReadme.isVisible().catch(() => false)) await branchReadme.click();
    await expect(diff.getByText("ACC_D10_EDIT", { exact: false }).first()).toBeVisible({ timeout: 30_000 });
  } catch (err) {
    await saveFailureArtifacts(page, host, "D10", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});
