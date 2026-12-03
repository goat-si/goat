import { expect, test } from "@playwright/test";
import { existsSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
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

test.setTimeout(300_000);

test("D34 managed worktree checkpoint rollback, terminal drawer pwd, and delegated child pwd stay inside worktree", async ({ page }) => {
  let host: ManagedHost | null = null;
  const steps: Record<string, string> = {};
  try {
    host = await startRealHost("D34");
    const project = createGitProject("D34");

    // Plant main-checkout state: record README bytes and add an untracked sentinel file ONLY in main checkout.
    const mainReadmePath = join(project, "README.md");
    const mainReadmeBefore = readFileSync(mainReadmePath);
    const mainUntrackedPath = join(project, "main-untracked-sentinel.txt");
    const mainUntrackedContent = "MAIN_UNTRACKED_SURVIVES_D34\n";
    writeFileSync(mainUntrackedPath, mainUntrackedContent, "utf8");

    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");

    const toolbar = page.locator("[data-new-thread-toolbar]");
    await toolbar.locator("[data-composer-context-control]").filter({ hasText: /Local|New worktree/ }).first().click();
    await page.getByRole("menuitemradio", { name: "New worktree" }).click();
    await expect(toolbar).toContainText("New worktree");

    // Step 1: Agent edits README.md inside the managed worktree, then we roll back the checkpoint.
    await sendComposerMessage(
      page,
      "Append a new line containing exactly D34_WT_EDIT_1 to README.md, then reply with exactly: ACC_D34_EDIT_DONE",
    );
    await waitForTimelineText(page, "ACC_D34_EDIT_DONE", 120_000);
    await waitForRunToFinish(page);

    const threadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(threadId).toBeTruthy();

    const cardPath = join(host.dataDir, "threads", threadId!, "card.json");
    let worktreePath: string | null = null;
    await expect
      .poll(() => {
        if (!existsSync(cardPath)) return null;
        const parsed = JSON.parse(readFileSync(cardPath, "utf8")) as {
          card?: { workspace?: { worktreePath?: string; managed?: boolean }; effectiveCwd?: string };
        };
        if (parsed.card?.workspace?.managed && parsed.card.workspace.worktreePath) {
          worktreePath = parsed.card.workspace.worktreePath;
          return worktreePath;
        }
        return null;
      })
      .not.toBeNull();
    expect(worktreePath).toBeTruthy();
    expect(realpathSync(worktreePath!)).not.toBe(realpathSync(project));

    const wtReadmePath = join(worktreePath!, "README.md");
    await expect.poll(() => readFileSync(wtReadmePath, "utf8"), { timeout: 15_000 }).toContain("D34_WT_EDIT_1");
    expect(Buffer.compare(readFileSync(mainReadmePath), mainReadmeBefore)).toBe(0);
    expect(readFileSync(mainUntrackedPath, "utf8")).toBe(mainUntrackedContent);

    // Trigger UI checkpoint rollback ("Edit from here" on user message 1 -> confirm "Restore files & edit").
    const userRow = page
      .locator('[data-timeline] [data-timeline-row-kind="message"][data-message-role="user"]')
      .first();
    await expect(userRow).toBeVisible({ timeout: 15_000 });
    await userRow.hover();
    const editFromHereBtn = userRow.getByRole("button", { name: "Edit from here" });
    await expect(editFromHereBtn).toBeVisible({ timeout: 15_000 });
    await editFromHereBtn.click();

    const restoreMenuItem = page.getByRole("menuitem", { name: /Restore files in this thread/ });
    if (await restoreMenuItem.isVisible({ timeout: 3_000 }).catch(() => false)) {
      await restoreMenuItem.click();
    }

    const confirmRestore = page.locator("[data-checkpoint-confirm-restore]");
    await expect(confirmRestore).toBeVisible({ timeout: 15_000 });
    await expect(confirmRestore).toBeEnabled({ timeout: 15_000 });
    await confirmRestore.click();
    await expect(confirmRestore).toHaveCount(0, { timeout: 30_000 });

    // Worktree README must be restored, main checkout README byte-identical, main untracked sentinel intact.
    await expect
      .poll(() => readFileSync(wtReadmePath, "utf8"), { timeout: 30_000 })
      .not.toContain("D34_WT_EDIT_1");
    expect(Buffer.compare(readFileSync(wtReadmePath), mainReadmeBefore)).toBe(0);
    expect(Buffer.compare(readFileSync(mainReadmePath), mainReadmeBefore)).toBe(0);
    expect(existsSync(mainUntrackedPath)).toBe(true);
    expect(readFileSync(mainUntrackedPath, "utf8")).toBe(mainUntrackedContent);
    steps.checkpointRollback = "PASS";

    // Step 2: Terminal drawer opens in the worktree directory (pwd).
    await page.evaluate(() => {
      const state = window as Window & { __accTerminalPaints?: string[] };
      state.__accTerminalPaints = [];
      const fill = CanvasRenderingContext2D.prototype.fillText;
      CanvasRenderingContext2D.prototype.fillText = function (text, x, y, maxWidth) {
        if (this.canvas.closest("[data-thread-terminal-drawer]")) state.__accTerminalPaints!.push(text);
        if (maxWidth === undefined) fill.call(this, text, x, y);
        else fill.call(this, text, x, y, maxWidth);
      };
    });
    await page.getByRole("button", { name: "Toggle terminal drawer" }).click();
    const drawer = page.locator("[data-thread-terminal-drawer]:visible");
    const terminal = drawer.locator('textarea[aria-label="Terminal input"]');
    await expect(terminal).toBeVisible({ timeout: 20_000 });
    await expect
      .poll(
        () =>
          page.evaluate(
            () =>
              (window as Window & { __accTerminalPaints?: string[] }).__accTerminalPaints?.some(
                (line) => line.includes("$") || line.includes("#") || line.includes("goat") || line.includes("demo"),
              ) ?? false,
          ),
        { timeout: 20_000 },
      )
      .toBe(true);
    await drawer.locator("canvas").first().click({ force: true });
    await terminal.focus();
    await page.keyboard.type("pwd > .d34_term_pwd");
    await page.keyboard.press("Enter");

    const wtTermPwdFile = join(worktreePath!, ".d34_term_pwd");
    await expect
      .poll(() => (existsSync(wtTermPwdFile) ? readFileSync(wtTermPwdFile, "utf8").trim() : ""), { timeout: 25_000 })
      .not.toBe("");
    const termPwd = readFileSync(wtTermPwdFile, "utf8").trim();
    expect(realpathSync(termPwd)).toBe(realpathSync(worktreePath!));
    expect(existsSync(join(project, ".d34_term_pwd"))).toBe(false);
    // Close terminal drawer so composer stays unobstructed.
    await page.getByRole("button", { name: "Toggle terminal drawer" }).click();
    steps.terminalDrawerPwd = "PASS";

    // Step 3: Child thread launched by task.create runs in the worktree (pwd), not the main checkout.
    await sendComposerMessage(
      page,
      "Use goat_call with path task.create to delegate one child task with task: 'Run pwd in a shell, write only the exact stdout of pwd to .d34_child_pwd in your current working directory, and reply with the exact path.' After the child finishes, reply with ACC_D34_CHILD_DONE and the path.",
    );
    await waitForTimelineText(page, "ACC_D34_CHILD_DONE", 150_000);
    await waitForRunToFinish(page, 120_000);

    const wtChildPwdFile = join(worktreePath!, ".d34_child_pwd");
    await expect
      .poll(() => (existsSync(wtChildPwdFile) ? readFileSync(wtChildPwdFile, "utf8").trim() : ""), { timeout: 25_000 })
      .not.toBe("");
    const childPwd = readFileSync(wtChildPwdFile, "utf8").trim();
    expect(realpathSync(childPwd)).toBe(realpathSync(worktreePath!));
    expect(existsSync(join(project, ".d34_child_pwd"))).toBe(false);
    // Re-check main checkout still completely untouched.
    expect(Buffer.compare(readFileSync(mainReadmePath), mainReadmeBefore)).toBe(0);
    expect(readFileSync(mainUntrackedPath, "utf8")).toBe(mainUntrackedContent);
    steps.childTaskCreatePwd = "PASS";

    console.log(`D34_STEPS=${JSON.stringify(steps)}`);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D34", `${String(err)}\nsteps=${JSON.stringify(steps)}`);
    throw err;
  } finally {
    await host?.stop();
  }
});
