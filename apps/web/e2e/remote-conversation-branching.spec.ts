// Editing an earlier message, restoring its files and switching versions on a thread that runs on another computer
// (scene remote-checkpoints, Mac Studio's thread). CAPTURE_REMOTE_BRANCH_SHOTS keeps light and dark screenshots for the PR.
import { expect, test, type Page } from "@playwright/test";

const SHOT_DIR = process.env.CAPTURE_REMOTE_BRANCH_SHOTS;

const MACHINE = { nodeId: "studio-node", name: "Mac Studio" };

/** Opens a finished thread from the sidebar's settled shelf. */
async function openSettledThread(page: Page, key: string) {
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-thread-item="' + key + '"]').first().click();
}

/** Records what the page asks its host to do, so the test can prove every call names the owning computer. */
async function recordFrames(page: Page) {
  await page.evaluate(() => {
    const w = window as unknown as { __goat2Fake: { send: (frame: Record<string, unknown>) => unknown }; __remoteBranchFrames: Record<string, unknown>[] };
    w.__remoteBranchFrames = [];
    const send = w.__goat2Fake.send.bind(w.__goat2Fake);
    w.__goat2Fake.send = (frame) => { w.__remoteBranchFrames.push(frame); return send(frame); };
  });
}

async function sentFrames(page: Page, type: string) {
  return page.evaluate((wanted) => (window as unknown as { __remoteBranchFrames: Array<Record<string, unknown>> }).__remoteBranchFrames.filter((f) => f.type === wanted), type);
}

for (const scheme of ["dark", "light"] as const) {
  test("edits, restores files and switches versions of a thread on another computer in " + scheme, async ({ page }) => {
    const shot = async (name: string) => {
      if (SHOT_DIR) await page.screenshot({ path: SHOT_DIR + "/remote-" + name + "-" + scheme + ".png", animations: "disabled" });
    };
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.emulateMedia({ colorScheme: scheme });
    await page.goto("/?fake=remote-checkpoints");
    await openSettledThread(page, "studio-node:t-studio-dash");
    const timeline = page.locator("[data-goat2-timeline-root]");
    await expect(timeline).toBeVisible({ timeout: 15_000 });
    await recordFrames(page);
    const edit = page.locator("[data-user-message-edit]").last();
    await expect(edit).toBeAttached({ timeout: 10_000 });
    await edit.click({ force: true });

    const editor = page.locator("[data-user-message-editor]");
    await expect(editor).toBeVisible();
    await editor.getByRole("textbox").fill("Run it again with a limit of four machines");
    await editor.locator("[data-restore-files-toggle]").click();
    await expect(editor).toContainText("fleet-load.ts");
    await shot("edit-with-files");
    await editor.locator("[data-user-message-resend]").click();
    await expect(editor).toBeHidden();

    const switcher = page.locator("[data-branch-switcher]").last();
    await expect(switcher.locator("[data-branch-counter]")).toHaveText("2 / 2", { timeout: 10_000 });
    await expect(timeline).toContainText("Run it again with a limit of four machines");
    await expect(switcher.locator("[data-branch-prev]")).toBeEnabled({ timeout: 10_000 });
    expect(await sentFrames(page, "checkpoint_restore")).toContainEqual(expect.objectContaining({ dryRun: true, machine: MACHINE }));
    const rewinds = await sentFrames(page, "rewind_branch");
    expect(rewinds).toHaveLength(1);
    expect(rewinds[0]).toMatchObject({ threadId: "t-studio-dash", machine: MACHINE, expectedPlanHash: "a".repeat(64) });
    expect(rewinds[0]).toHaveProperty("restoreCheckpointTurn");
    await shot("version-2");
    await switcher.locator("[data-branch-prev]").click();
    await expect(switcher.locator("[data-branch-counter]")).toHaveText("1 / 2");
    await expect(timeline).not.toContainText("Run it again with a limit of four machines");
    expect(await sentFrames(page, "switch_branch")).toEqual([expect.objectContaining({ threadId: "t-studio-dash", machine: MACHINE })]);
    await shot("version-1");
  });
}
