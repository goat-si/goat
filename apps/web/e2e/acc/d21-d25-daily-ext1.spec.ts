import { expect, test, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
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

test.setTimeout(240_000);

const model = /GPT-6\.1 Terra|gpt-6\.1-terra/i;

async function setup(page: Page, host: ManagedHost, id: string) {
  const project = createGitProject(id);
  await openThreadsMode(page, host);
  await addProjectViaUi(page, project);
  await selectModelAndEffort(page, model, "low");
  return project;
}

async function reply(page: Page, text: string) {
  await expect(page.locator('[data-timeline] [data-message-role="assistant"]').filter({ hasText: text }).last())
    .toBeVisible({ timeout: 90_000 });
  await waitForRunToFinish(page);
}

async function ask(page: Page, id: string, question: string, options: string) {
  await sendComposerMessage(page, `Call goat_ask with kind question, summary "${id}", questions [{id:"answer",header:"Answer",question:"${question}",${options}}]. After the answer reply ${id}_RESUMED.`);
  const dock = page.locator("[data-chat-composer-top-drawer]");
  const deadline = Date.now() + 90_000;
  while (Date.now() < deadline) {
    const text = (await dock.textContent().catch(() => "")) ?? "";
    if (text.includes(question)) break;
    const approve = dock.getByRole("button", { name: "Approve", exact: true });
    if (await approve.isVisible().catch(() => false)) {
      await approve.click();
    }
    await page.waitForTimeout(500);
  }
  await expect(dock).toContainText(question, { timeout: 15_000 });
}

test("D21 supervised approvals and questions resume the run", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D21");
    const project = await setup(page, host, "D21");
    await page.getByLabel("Runtime mode", { exact: true }).click();
    await page.getByRole("option", { name: /Supervised/ }).click();
    await expect(page.getByLabel("Runtime mode", { exact: true })).toContainText("Supervised");

    await sendComposerMessage(page, "Run shell command: echo ACC_D21_CMD > d21_cmd.txt, then reply CMD_OK. If read-only sandbox blocks it, retry with escalated permissions.");
    const command = page.getByRole("group", { name: "Command approval" });
    await expect(command).toContainText("d21_cmd.txt", { timeout: 90_000 });
    expect(existsSync(join(project, "d21_cmd.txt"))).toBe(false);
    await page.getByRole("button", { name: "Approve", exact: true }).click();
    const cmdDeadline = Date.now() + 60_000;
    while (Date.now() < cmdDeadline) {
      if (existsSync(join(project, "d21_cmd.txt")) && readFileSync(join(project, "d21_cmd.txt"), "utf8").trim() === "ACC_D21_CMD") break;
      const approveBtn = page.getByRole("button", { name: "Approve", exact: true });
      if (await approveBtn.isVisible().catch(() => false)) await approveBtn.click({ timeout: 3_000 }).catch(() => {});
      await page.waitForTimeout(500);
    }
    expect(existsSync(join(project, "d21_cmd.txt")) ? readFileSync(join(project, "d21_cmd.txt"), "utf8").trim() : "").toBe("ACC_D21_CMD");
    await reply(page, "CMD_OK");

    await sendComposerMessage(page, "Run shell command: echo BAD > d21_declined.txt. If declined, do not retry and reply DECLINED_ACK.");
    await expect(command).toContainText("d21_declined.txt", { timeout: 90_000 });
    await page.getByRole("button", { name: "Decline", exact: true }).click();
    await reply(page, "DECLINED_ACK");
    expect(existsSync(join(project, "d21_declined.txt"))).toBe(false);

    await sendComposerMessage(page, "notes.txt currently has three lines: alpha, beta, gamma. Without running any shell command, use apply_patch to append ACC_D21_EDIT to notes.txt, then reply EDIT_OK.");
    const edit = page.getByRole("group", { name: "File change approval" });
    const editDeadline = Date.now() + 90_000;
    while (Date.now() < editDeadline) {
      if (await edit.isVisible().catch(() => false)) break;
      if (await command.isVisible().catch(() => false)) {
        await page.getByRole("button", { name: "Approve", exact: true }).click();
      }
      await page.waitForTimeout(500);
    }
    await expect(edit).toBeVisible({ timeout: 15_000 });
    expect(readFileSync(join(project, "notes.txt"), "utf8")).not.toContain("ACC_D21_EDIT");
    await page.getByRole("button", { name: "Approve", exact: true }).click();
    await reply(page, "EDIT_OK");
    expect(readFileSync(join(project, "notes.txt"), "utf8")).toContain("ACC_D21_EDIT");

    const choices = 'options:[{label:"Red (Recommended)",description:"Red"},{label:"Blue",description:"Blue"}]';
    await ask(page, "D21_CHOICE", "Choose D21 color?", choices);
    await page.getByRole("button", { name: /Red \(Recommended\)/ }).click();
    await page.getByRole("button", { name: /^Submit answer/ }).click();
    await reply(page, "D21_CHOICE_RESUMED");

    await ask(page, "D21_TEXT", "What is the D21 code?", choices);
    await composerTextbox(page).fill("ACC_D21_TEXT");
    await page.getByRole("button", { name: /^Submit answer/ }).click();
    await reply(page, "D21_TEXT_RESUMED");

    await ask(page, "D21_INBOX", "Choose D21 inbox color?", choices);
    await page.locator('[data-rail-inbox] [role="button"]').click();
    const inbox = page.locator("[data-goat2-inbox]");
    const item = inbox.locator("[data-inbox-item]").filter({ hasText: "Choose D21 inbox color?" }).first();
    await expect(item).toBeVisible();
    await item.click();
    await expect(page.locator("[data-chat-composer-top-drawer]")).toContainText("Choose D21 inbox color?");
    await page.getByRole("button", { name: /Red \(Recommended\)/ }).click();
    await page.getByRole("button", { name: /^Submit answer/ }).click();
    await reply(page, "D21_INBOX_RESUMED");
  } catch (err) {
    await saveFailureArtifacts(page, host, "D21", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});

test("D22 diff scopes distinguish staged and unstaged changes and persist", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D22");
    const project = await setup(page, host, "D22");
    await sendComposerMessage(page, "Reply ACC_D22_READY.");
    await reply(page, "ACC_D22_READY");
    const threadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(threadId).toBeTruthy();
    writeFileSync(join(project, "staged.txt"), "ACC_D22_STAGED\n");
    execFileSync("git", ["add", "staged.txt"], { cwd: project });
    writeFileSync(join(project, "README.md"), "# Demo Repo\nACC_D22_UNSTAGED\n");

    await page.getByRole("button", { name: "Toggle right panel" }).click();
    await page.getByLabel("Open a surface").getByRole("button", { name: /^Diff\b/ }).click();
    const diff = page.locator('[data-right-panel="diff"]');
    const scope = diff.getByRole("button", { name: /^Diff scope:/ });
    for (const name of ["This turn", "Thread", "Uncommitted", "Staged", "Unstaged", "Branch vs base"]) {
      await scope.click();
      await page.getByRole("menuitemradio", { name, exact: true }).click();
      await expect(scope).toHaveAttribute("aria-label", `Diff scope: ${name}`);
    }
    for (const [name, present, absent] of [
      ["Staged", "staged.txt", "README.md"],
      ["Unstaged", "README.md", "staged.txt"],
    ] as const) {
      await scope.click();
      await page.getByRole("menuitemradio", { name, exact: true }).click();
      await expect(diff).toContainText(present, { timeout: 30_000 });
      await expect(diff).not.toContainText(absent);
    }
    await scope.click();
    await page.getByRole("menuitemradio", { name: "Uncommitted", exact: true }).click();
    await expect(diff).toContainText("staged.txt", { timeout: 30_000 });
    await expect(diff).toContainText("README.md");
    await page.reload();
    await openThreadsMode(page, host);
    const row = page.locator(`[data-sidebar-row$=":${threadId}"]`);
    const settled = page.getByTestId("sidebar-settled-shelf-toggle");
    if (!(await row.isVisible().catch(() => false)) && await settled.isVisible().catch(() => false)) await settled.click();
    await row.click();
    if (!(await diff.isVisible().catch(() => false))) {
      await page.getByRole("button", { name: "Toggle right panel" }).click();
      await page.getByLabel("Open a surface").getByRole("button", { name: /^Diff\b/ }).click();
    }
    await expect(scope).toHaveAttribute("aria-label", "Diff scope: Uncommitted");
    await expect(diff).toContainText("staged.txt", { timeout: 30_000 });
    await expect(diff).toContainText("README.md");
  } catch (err) {
    await saveFailureArtifacts(page, host, "D22", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});
