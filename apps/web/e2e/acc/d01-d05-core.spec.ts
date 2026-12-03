import { expect, test, type Page } from "@playwright/test";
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

test.setTimeout(175_000);

async function setup(page: Page, host: ManagedHost, id: string) {
  const project = createGitProject(id);
  await openThreadsMode(page, host);
  await addProjectViaUi(page, project);
  await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");
}

function assistantReply(page: Page, text: string) {
  return page.locator('[data-timeline] [data-timeline-row-kind="message"][data-message-role="assistant"]')
    .filter({ hasText: text }).last();
}

async function restoreThread(page: Page, host: ManagedHost, threadId: string) {
  await page.goto(host.appUrl(), { waitUntil: "domcontentloaded" });
  await openThreadsMode(page, host);
  const threadRow = page.locator(`[data-sidebar-row$=":${threadId}"]`);
  if (!(await threadRow.isVisible().catch(() => false))) {
    const settled = page.getByTestId("sidebar-settled-shelf-toggle");
    if (await settled.isVisible().catch(() => false)) await settled.click();
  }
  await expect(threadRow).toBeVisible({ timeout: 20_000 });
  await threadRow.click();
  await expect(page.locator(`[data-timeline="${threadId}"]`)).toBeVisible();
}

test("D1: a new thread receives and completes a streamed reply", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D1");
    await setup(page, host, "D1");
    await sendComposerMessage(page, "Reply with exactly: ACC_D1_OK");
    await expect(assistantReply(page, "ACC_D1_OK")).toBeVisible({ timeout: 90_000 });
    await waitForRunToFinish(page);
    await expect(assistantReply(page, "ACC_D1_OK")).toBeVisible();
    await expect(page.getByRole("button", { name: "Stop", exact: true })).toHaveCount(0);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D1", String(err));
    throw err;
  } finally {
    if (host) await host.stop();
  }
});

test("D2a: file-edit tool change shows Worked for and changed-files card under final answer", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D2a");
    await setup(page, host, "D2a");
    await sendComposerMessage(
      page,
      "Use your file editing tool (apply_patch, not a shell command) to append the line ACC_D2A_LINE to notes.txt, then reply ACC_D2A_DONE.",
    );
    await expect(assistantReply(page, "ACC_D2A_DONE")).toBeVisible({ timeout: 90_000 });
    await waitForRunToFinish(page);
    await expect(
      page.locator('[data-timeline-row-kind="turn-fold"]').getByRole("button", { name: /^Worked/ }).last(),
    ).toBeVisible();
    const replyRow = assistantReply(page, "ACC_D2A_DONE");
    const card = replyRow.locator("[data-changed-files-card]");
    await expect(card).toBeVisible({ timeout: 20_000 });
    await expect(card).toHaveCount(1);
    const toggle = card.locator("[data-changed-files-toggle]");
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await expect(card.locator("[data-changed-file-row]")).toHaveCount(0);
    await toggle.click();
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    await expect(card.locator('[data-changed-file-row="notes.txt"]')).toBeVisible({ timeout: 10_000 });

    // Card must stay collapsed by default after a thread switch and after a reload.
    const threadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(threadId).toBeTruthy();
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    const rowAfterSwitch = page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid]`);
    if (!(await rowAfterSwitch.isVisible().catch(() => false))) {
      const settled = page.getByTestId("sidebar-settled-shelf-toggle");
      if ((await settled.isVisible().catch(() => false)) && (await settled.getAttribute("aria-expanded")) !== "true") {
        await settled.click();
      }
    }
    await expect(rowAfterSwitch).toBeVisible({ timeout: 15_000 });
    await rowAfterSwitch.click();
    const cardAfterSwitch = assistantReply(page, "ACC_D2A_DONE").locator("[data-changed-files-card]");
    await expect(cardAfterSwitch).toBeVisible({ timeout: 15_000 });
    await expect(cardAfterSwitch.locator("[data-changed-files-toggle]")).toHaveAttribute("aria-expanded", "false");
    await expect(cardAfterSwitch.locator("[data-changed-file-row]")).toHaveCount(0);

    await page.reload({ waitUntil: "domcontentloaded" });
    await openThreadsMode(page, host);
    const rowAfterReload = page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid]`);
    if (!(await rowAfterReload.isVisible().catch(() => false))) {
      const settled = page.getByTestId("sidebar-settled-shelf-toggle");
      if ((await settled.isVisible().catch(() => false)) && (await settled.getAttribute("aria-expanded")) !== "true") {
        await settled.click();
      }
    }
    await expect(rowAfterReload).toBeVisible({ timeout: 15_000 });
    await rowAfterReload.click();
    const cardAfterReload = assistantReply(page, "ACC_D2A_DONE").locator("[data-changed-files-card]");
    await expect(cardAfterReload).toBeVisible({ timeout: 15_000 });
    await expect(cardAfterReload.locator("[data-changed-files-toggle]")).toHaveAttribute("aria-expanded", "false");
    await expect(cardAfterReload.locator("[data-changed-file-row]")).toHaveCount(0);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D2a", String(err));
    throw err;
  } finally {
    if (host) await host.stop();
  }
});

test("D2b: shell-only file edit shows Worked for and collapsed changed-files card; >20 files caps at 20 with show-all", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D2b");
    await setup(page, host, "D2b");
    await sendComposerMessage(
      page,
      "Using ONLY a shell command (do NOT use apply_patch), run: printf 'ACC_D2B_LINE\\n' >> notes.txt, then reply ACC_D2B_DONE.",
    );
    await expect(assistantReply(page, "ACC_D2B_DONE")).toBeVisible({ timeout: 90_000 });
    await waitForRunToFinish(page);
    await expect(
      page.locator('[data-timeline-row-kind="turn-fold"]').getByRole("button", { name: /^Worked/ }).last(),
    ).toBeVisible();
    const replyRow = assistantReply(page, "ACC_D2B_DONE");
    const card = replyRow.locator("[data-changed-files-card]");
    await expect(card).toBeVisible({ timeout: 20_000 });
    await expect(card).toHaveCount(1);
    const toggle = card.locator("[data-changed-files-toggle]");
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await expect(card.locator("[data-changed-file-row]")).toHaveCount(0);
    await toggle.click();
    await expect(card.locator('[data-changed-file-row="notes.txt"]')).toBeVisible({ timeout: 10_000 });

    // >20 changed files: collapsed by default, expanded shows 20 rows plus [data-changed-files-show-all].
    await sendComposerMessage(
      page,
      "Using ONLY a shell command, create 22 files named cap_01.txt through cap_22.txt with one line each (for i in $(seq -w 1 22); do echo line_$i > cap_$i.txt; done), then reply ACC_D2B_CAP22_DONE.",
    );
    await expect(assistantReply(page, "ACC_D2B_CAP22_DONE")).toBeVisible({ timeout: 90_000 });
    await waitForRunToFinish(page);
    const capCard = assistantReply(page, "ACC_D2B_CAP22_DONE").locator("[data-changed-files-card]");
    await expect(capCard).toBeVisible({ timeout: 20_000 });
    const capToggle = capCard.locator("[data-changed-files-toggle]");
    await expect(capToggle).toHaveAttribute("aria-expanded", "false");
    await expect(capCard.locator("[data-changed-file-row]")).toHaveCount(0);
    await capToggle.click();
    await expect(capCard.locator("[data-changed-file-row]")).toHaveCount(20, { timeout: 10_000 });
    await expect(capCard.locator("[data-changed-files-show-all]")).toBeVisible({ timeout: 10_000 });
  } catch (err) {
    await saveFailureArtifacts(page, host, "D2b", String(err));
    throw err;
  } finally {
    if (host) await host.stop();
  }
});

test("D2c: no-change run renders no changed-files card", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D2c");
    await setup(page, host, "D2c");
    await sendComposerMessage(page, "Do not edit or create any files. Reply with exactly: ACC_D2C_NOOP");
    await expect(assistantReply(page, "ACC_D2C_NOOP")).toBeVisible({ timeout: 90_000 });
    await waitForRunToFinish(page);
    await expect(page.locator("[data-changed-files-card]")).toHaveCount(0);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D2c", String(err));
    throw err;
  } finally {
    if (host) await host.stop();
  }
});

test("D3: edit, reorder, delete, and steer queued messages", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D3");
    await setup(page, host, "D3");
    await sendComposerMessage(page, "Run shell command sleep 30 && echo FIRST_DONE, then reply FIRST_DONE.");
    await expect(page.getByRole("button", { name: "Stop", exact: true })).toBeVisible({ timeout: 30_000 });
    // Default followUpBehavior is "steer" (same as GOAT 1): Ctrl+Enter queues instead of steering.
    const box = composerTextbox(page);
    await box.click();
    await box.fill("SECOND_QUEUED");
    await box.press("ControlOrMeta+Enter");
    await box.fill("THIRD_QUEUED");
    await box.press("ControlOrMeta+Enter");
    const grips = page.getByRole("button", { name: "Reorder queued message (arrow keys)" });
    await expect(grips).toHaveCount(2);
    const row = (index: number) => grips.nth(index).locator("..");
    await expect(row(0)).toContainText("SECOND_QUEUED");
    await expect(row(1)).toContainText("THIRD_QUEUED");
    await row(1).getByRole("button", { name: "Edit queued message" }).click();
    await expect(composerTextbox(page)).toHaveText("THIRD_QUEUED");
    await composerTextbox(page).fill("THIRD_EDITED: reply exactly ACC_D3_STEER_OK.");
    await composerTextbox(page).press("Enter");
    await expect(row(1)).toContainText("THIRD_EDITED");
    await grips.nth(1).focus();
    await page.keyboard.press("ArrowUp");
    await expect(row(0)).toContainText("THIRD_EDITED");
    await expect(row(1)).toContainText("SECOND_QUEUED");
    await row(1).getByRole("button", { name: "Delete queued message" }).click();
    await expect(grips).toHaveCount(1);
    await expect(row(0)).toContainText("THIRD_EDITED");
    await row(0).getByRole("button", { name: "Steer now" }).click();
    await expect(grips).toHaveCount(0, { timeout: 30_000 });
    await waitForTimelineText(page, "THIRD_EDITED");
    await expect(assistantReply(page, "ACC_D3_STEER_OK")).toBeVisible({ timeout: 90_000 });
    await waitForRunToFinish(page);
    await expect(page.locator("[data-timeline]")).not.toContainText("SECOND_QUEUED");
  } catch (err) {
    await saveFailureArtifacts(page, host, "D3", String(err));
    throw err;
  } finally {
    if (host) await host.stop();
  }
});

test("D4: Stop leaves the thread ready for another message", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D4");
    await setup(page, host, "D4");
    await sendComposerMessage(page, "Run shell command sleep 30 && echo NEVER_FINISH.");
    const stop = page.getByRole("button", { name: "Stop", exact: true });
    await expect(stop).toBeVisible({ timeout: 30_000 });
    await stop.click();
    await expect(stop).toHaveCount(0, { timeout: 30_000 });
    await sendComposerMessage(page, "Reply with exactly: ACC_D4_AFTER_STOP");
    await expect(assistantReply(page, "ACC_D4_AFTER_STOP")).toBeVisible({ timeout: 90_000 });
    await waitForRunToFinish(page);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D4", String(err));
    throw err;
  } finally {
    if (host) await host.stop();
  }
});

test("D5: thread, timeline, and question survive host restarts", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D5");
    await setup(page, host, "D5");
    await sendComposerMessage(page, "Reply with exactly: ACC_D5_TURN1");
    await expect(assistantReply(page, "ACC_D5_TURN1")).toBeVisible({ timeout: 90_000 });
    await waitForRunToFinish(page);
    const threadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(threadId).toBeTruthy();
    if (!threadId) throw new Error("thread has no timeline id");
    await host.restart();
    await restoreThread(page, host, threadId);
    await expect(assistantReply(page, "ACC_D5_TURN1")).toBeVisible();

    await sendComposerMessage(page, "Run shell command sleep 20 && echo ACC_D5_SLEEP_DONE.");
    await expect(page.getByRole("button", { name: "Stop", exact: true })).toBeVisible({ timeout: 30_000 });
    await host.restart();
    await restoreThread(page, host, threadId);
    await expect(assistantReply(page, "ACC_D5_TURN1")).toBeVisible();
    await waitForTimelineText(page, "ACC_D5_SLEEP_DONE");

    await sendComposerMessage(page, 'Call goat_ask with kind question, summary "ACC_D5_QUESTION", and questions [{id:"choice",header:"Choice",question:"ACC_D5_QUESTION?",options:[{label:"Yes (Recommended)",description:"Yes"},{label:"No",description:"No"}]}].');
    const question = page.locator("[data-pending-user-input-toggle]");
    await expect(question).toBeVisible({ timeout: 90_000 });
    await expect(page.getByRole("button", { name: /Yes \(Recommended\)/ })).toBeVisible();
    await host.restart();
    await restoreThread(page, host, threadId);
    await expect(assistantReply(page, "ACC_D5_TURN1")).toBeVisible();
    await expect(question).toBeVisible({ timeout: 30_000 });
    await expect(page.getByRole("button", { name: /Yes \(Recommended\)/ })).toBeVisible();
  } catch (err) {
    await saveFailureArtifacts(page, host, "D5", String(err));
    throw err;
  } finally {
    if (host) await host.stop();
  }
});
