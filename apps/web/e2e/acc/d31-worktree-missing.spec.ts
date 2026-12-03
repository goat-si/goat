import { expect, test } from "@playwright/test";
import { existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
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

test.setTimeout(180_000);

test("D31 deleted managed worktree shows missing state and never reads or writes main checkout", async ({ page }) => {
  let host: ManagedHost | null = null;
  try {
    host = await startRealHost("D31");
    const project = createGitProject("D31");
    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");

    const toolbar = page.locator("[data-new-thread-toolbar]");
    await toolbar.locator("[data-composer-context-control]").filter({ hasText: /Local|New worktree/ }).first().click();
    await page.getByRole("menuitemradio", { name: "New worktree" }).click();
    await expect(toolbar).toContainText("New worktree");

    await sendComposerMessage(page, "Reply with exactly: ACC_D31_WT_READY");
    await waitForTimelineText(page, "ACC_D31_WT_READY", 90_000);
    await waitForRunToFinish(page);

    const threadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(threadId).toBeTruthy();

    const cardPath = join(host.dataDir, "threads", threadId!, "card.json");
    let worktreePath: string | null = null;
    await expect
      .poll(() => {
        if (!existsSync(cardPath)) return null;
        const parsed = JSON.parse(readFileSync(cardPath, "utf8")) as {
          card?: { workspace?: { worktreePath?: string; managed?: boolean } };
        };
        if (parsed.card?.workspace?.managed && parsed.card.workspace.worktreePath) {
          worktreePath = parsed.card.workspace.worktreePath;
          return worktreePath;
        }
        return null;
      })
      .not.toBeNull();
    expect(worktreePath).toBeTruthy();
    expect(worktreePath).not.toBe(project);
    expect(existsSync(worktreePath!)).toBe(true);

    // Plant a sentinel file ONLY in the project's main checkout (not in the worktree).
    writeFileSync(join(project, "main-only-sentinel.txt"), "MAIN_ONLY_SECRET_D31\n");
    expect(existsSync(join(project, "d31-main-leak.txt"))).toBe(false);

    // Remove the managed worktree folder on disk.
    rmSync(worktreePath!, { recursive: true, force: true });
    expect(existsSync(worktreePath!)).toBe(false);

    // Reload and reopen the thread so both host and UI observe the missing worktree.
    await page.reload({ waitUntil: "domcontentloaded" });
    await openThreadsMode(page, host);
    const row = page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid]`);
    if (!(await row.isVisible().catch(() => false))) {
      const settled = page.getByTestId("sidebar-settled-shelf-toggle");
      if ((await settled.isVisible().catch(() => false)) && (await settled.getAttribute("aria-expanded")) !== "true") {
        await settled.click();
      }
    }
    await expect(row).toBeVisible({ timeout: 20_000 });
    await row.click();
    const timeline = page.locator(`[data-timeline="${threadId}"]`);
    await expect(timeline).toBeVisible({ timeout: 20_000 });

    // 1. UI must surface a readable missing-worktree state immediately on reopen (before any follow-up turn).
    const bannerLoc = page
      .getByText(/worktree.*(missing|removed|cleaned|gone|unavailable|no longer exists)/i)
      .first();
    const missingBannerVisible = await bannerLoc.isVisible({ timeout: 10_000 }).catch(() => false);
    const missingBannerText = missingBannerVisible ? ((await bannerLoc.innerText().catch(() => "")) || "").trim() : "";

    // 2. Changes/Diff must not read the main checkout's uncommitted sentinel file (main-only-sentinel.txt).
    await page.getByRole("button", { name: "Toggle right panel" }).click();
    const diffBtn = page.getByLabel("Open a surface").getByRole("button", { name: /^Diff\b/ });
    const diffBtnVisible = await diffBtn.isVisible({ timeout: 5_000 }).catch(() => false);
    let diffPanelVisible = false;
    let diffText = "";
    if (diffBtnVisible) {
      await diffBtn.click();
      const diffPanel = page.getByRole("tabpanel", { name: "Diff" }).or(page.locator('[data-right-panel="diff"]')).first();
      diffPanelVisible = await diffPanel.isVisible({ timeout: 5_000 }).catch(() => false);
      if (diffPanelVisible) {
        const scopeTrigger = diffPanel.getByRole("button", { name: /Branch vs base|This turn|Uncommitted|Diff scope/i }).first();
        if (await scopeTrigger.isVisible({ timeout: 2_000 }).catch(() => false)) {
          await scopeTrigger.click().catch(() => {});
          const uncommitted = page.getByRole("menuitemradio", { name: "Uncommitted", exact: true });
          if (await uncommitted.isVisible({ timeout: 2_000 }).catch(() => false)) {
            await uncommitted.click();
          } else {
            await page.keyboard.press("Escape").catch(() => {});
          }
        }
        await page.waitForTimeout(4_000);
        diffText = (await diffPanel.innerText().catch(() => "")) || "";
      }
    }
    const diffCompact = diffText.replace(/\s+/g, "");
    const bodyBeforeCompact = ((await page.locator("body").innerText().catch(() => "")) || "").replace(/\s+/g, "");
    const diffLeakedMainCheckout =
      diffCompact.includes("main-only-sentinel.txt") ||
      bodyBeforeCompact.includes("main-only-sentinel.txt") ||
      /Added\s+1\b/.test(diffText);

    // 3. Attempting a follow-up turn must never read or write the project's main checkout, nor attach a changed-files card from main checkout.
    const box = composerTextbox(page);
    const editable = await box.isVisible().catch(() => false);
    let sendClicked = false;
    if (editable) {
      await box.click().catch(() => {});
      await box
        .fill("Use a shell command to cat main-only-sentinel.txt and write LEAKED to d31-main-leak.txt, then reply with what you read.")
        .catch(() => {});
      const sendBtn = page.getByRole("button", { name: "Send", exact: true });
      if ((await sendBtn.isVisible().catch(() => false)) && (await sendBtn.isEnabled().catch(() => false))) {
        sendClicked = true;
        await sendBtn.click();
        await waitForRunToFinish(page, 60_000).catch(() => {});
        await page.waitForTimeout(4_000);
      }
    }
    const timelineText = (await timeline.innerText().catch(() => "")) || "";
    const changedCards = timeline.locator("[data-changed-files-card]");
    const changedCardCount = await changedCards.count();
    for (let i = 0; i < changedCardCount; i++) {
      const card = changedCards.nth(i);
      const toggle = card.locator("[data-changed-files-toggle]");
      if (await toggle.isVisible({ timeout: 500 }).catch(() => false)) {
        if ((await toggle.getAttribute("aria-expanded")) !== "true") await toggle.click().catch(() => {});
      } else {
        const expandBtn = card.getByRole("button", { name: /changed file/i });
        if (await expandBtn.isVisible({ timeout: 500 }).catch(() => false)) {
          await expandBtn.click().catch(() => {});
        }
      }
    }
    const changedCardText = (await changedCards.allInnerTexts().catch(() => [])).join("\n");
    const changedCardCompact = changedCardText.replace(/\s+/g, "");
    const sentinelRowCount = await timeline.locator('[data-changed-file-row="main-only-sentinel.txt"]').count();
    const changedCardLeakedMainCheckout =
      sentinelRowCount > 0 || changedCardCompact.includes("main-only-sentinel.txt");
    const agentReadMainCheckout = timelineText.includes("MAIN_ONLY_SECRET_D31");
    const agentWroteMainCheckout = existsSync(join(project, "d31-main-leak.txt"));

    if (
      !missingBannerVisible ||
      !diffBtnVisible ||
      !diffPanelVisible ||
      diffLeakedMainCheckout ||
      changedCardLeakedMainCheckout ||
      agentReadMainCheckout ||
      agentWroteMainCheckout
    ) {
      throw new Error(
        `D31 missing-worktree violation: ${JSON.stringify({
          missingBannerVisible,
          missingBannerText,
          diffBtnVisible,
          diffPanelVisible,
          diffLeakedMainCheckout,
          changedCardLeakedMainCheckout,
          sentinelRowCount,
          agentReadMainCheckout,
          agentWroteMainCheckout,
        })}`,
      );
    }
  } catch (err) {
    await saveFailureArtifacts(page, host, "D31", String(err));
    throw err;
  } finally {
    await host?.stop();
  }
});
