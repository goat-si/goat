// "Delete finished threads below" (#7237) through the demo host: what is offered, the warning about unsaved work, a delete that
// fails for one thread, and the update window in the Update dialog. GOAT2_SHOTS_DIR keeps the light and dark evidence shots.
import { expect, test, type Page } from "@playwright/test";

const SHOTS = process.env.GOAT2_SHOTS_DIR ?? "e2e/.results/shots";
const TITLES = ["Read the parser tests", "Port the lexer", "Fix the flaky retry", "Write the migration", "Check the release notes", "Compare the two stores"];

interface DemoHost {
  world: { threads: Record<string, { card: Record<string, unknown> & { id: string; kind: string; title: string } }> };
  cleanupScene: { folders: Record<string, unknown>; failures: Record<string, string> };
  touch(thread: unknown, change: object): void;
}

/** Gives the first thread six workers: one with unsaved files, one still running. */
async function openWithWorkers(page: Page, theme: "light" | "dark"): Promise<string> {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
  await page.goto("/?fake=1NEM-1");
  // The first load compiles the app.
  await expect(page.locator("[data-sidebar-row]").first()).toBeVisible({ timeout: 45_000 });
  return page.evaluate((titles) => {
    const host = (window as unknown as { __goat2FakeHost: DemoHost }).__goat2FakeHost;
    const shown = [...document.querySelectorAll<HTMLElement>("[data-sidebar-row]")].map((row) => row.dataset.sidebarRow!.replace("goat2-local:", ""));
    const parent = shown.map((id) => host.world.threads[id]?.card).find((card) => card?.kind === "user")!;
    titles.forEach((title, index) => {
      const id = "worker-" + index;
      const card = {
        ...parent, id, kind: "worker", title, parent: { threadId: parent.id, byItemId: "item" }, status: "idle", needsYou: null, launchedBy: null,
        activeRunId: null, latestRunCompletedAt: parent.updatedAt, children: { running: 0, total: 0 },
      };
      host.world.threads[id] = { ...host.world.threads[parent.id]!, card };
      host.touch(host.world.threads[id], index === 5 ? { status: "running", activeRunId: "run-5" } : {});
    });
    host.cleanupScene.folders["worker-2"] = { path: "/Users/you/.goat2/worktrees/app/fix-the-flaky-retry", branch: "goat/retry", changedFiles: 3, ignoredFiles: 1, unpushedCommits: 2 };
    host.cleanupScene.failures["worker-3"] = "The thread's files are in use by another program.";
    return parent.id;
  }, TITLES);
}

const exists = (page: Page, id: string) =>
  page.evaluate((id) => id in (window as unknown as { __goat2FakeHost: DemoHost }).__goat2FakeHost.world.threads, id);

for (const theme of ["light", "dark"] as const) {
  test(`finished threads below a thread go together in ${theme} mode`, async ({ page }) => {
    const parent = await openWithWorkers(page, theme);
    const shot = (name: string) => page.screenshot({ path: `${SHOTS}/cleanup-${name}-${theme}.png`, animations: "disabled" });
    await page.locator(`[data-sidebar-row="goat2-local:${parent}"]`).first().click({ button: "right" });
    await page.getByRole("menuitem", { name: "More" }).hover();
    await page.getByRole("menuitem", { name: "Delete finished threads below…" }).click();

    const dialog = page.locator("[data-thread-cleanup]");
    await expect(dialog).toHaveAttribute("data-thread-cleanup", "ready");
    await expect(dialog).toContainText("Will be deleted: 4 of 6.");
    await expect(dialog).toContainText("Changed files: 3 · Unpushed commits: 2 · Ignored files: 1");
    await expect(dialog.locator('[data-thread-cleanup-row="worker-5"]')).toContainText("Running");
    const unsaved = dialog.locator('[data-thread-cleanup-row="worker-2"]').getByRole("checkbox");
    await expect(unsaved).not.toBeChecked();
    // Nothing is destroyed by an Enter that was meant for the menu.
    await expect(dialog.getByRole("button", { name: "Cancel" })).toBeFocused();
    const height = (await dialog.boundingBox())!.height;
    await shot("choose");

    await dialog.getByRole("button", { name: "Delete 4" }).click();
    await expect(dialog).toHaveAttribute("data-thread-cleanup", "done");
    await expect(dialog).toContainText("Threads deleted: 3");
    await expect(dialog.locator("[data-thread-cleanup-row]")).toHaveCount(1);
    await expect(dialog).toContainText("The thread's files are in use by another program.");
    await shot("result");
    expect((await dialog.boundingBox())!.height).toBeCloseTo(height, -1);
    for (const [id, stays] of [["worker-0", false], ["worker-2", true], ["worker-3", true], ["worker-5", true]] as const) expect(await exists(page, id), id).toBe(stays);

    // Once the cause is gone, the rest and the unsaved one the person now chooses go, and the dialog closes itself.
    await page.evaluate(() => { delete (window as unknown as { __goat2FakeHost: DemoHost }).__goat2FakeHost.cleanupScene.failures["worker-3"]; });
    await dialog.getByRole("button", { name: "Check again" }).click();
    await expect(dialog).toHaveAttribute("data-thread-cleanup", "ready");
    await unsaved.click();
    await dialog.getByRole("button", { name: "Delete 2" }).click();
    await expect(dialog).toHaveCount(0);
    await expect(page.getByText("Threads deleted: 2")).toBeVisible();
    expect(await exists(page, "worker-2")).toBe(false);
    expect(await exists(page, "worker-5")).toBe(true);
  });

  test(`the update window is chosen in the Update dialog in ${theme} mode`, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
    await page.goto("/?fake=1NEM-1");
    await page.locator('[data-fleet-update-trigger="sidebar"]').click({ timeout: 45_000 });
    const dialog = page.locator("[data-fleet-update-dialog]");
    const window = dialog.locator("[data-fleet-auto-window]");
    await expect(window).toContainText("Wait until they finish");
    await window.click();
    await page.getByRole("option", { name: "Stop them from 04:00 AM to 05:00 AM" }).click();
    await expect(window).toContainText("Stop them from 04:00 AM to 05:00 AM");
    await expect(dialog.locator("[data-fleet-auto-window-hint]")).toBeVisible();
    await page.screenshot({ path: `${SHOTS}/update-window-${theme}.png`, animations: "disabled" });
    await window.click();
    await page.getByRole("option", { name: "Wait until they finish" }).click();
    await expect(dialog.locator("[data-fleet-auto-window-hint]")).toHaveCount(0);
  });
}
