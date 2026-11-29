// Lane P5-U: the thread row's v1 actions on GOAT 2's thread sidebar (docs/lanes/PART5.md "P5-U"): v1's context menu
// (buildThreadActionMenuItems through v1's DOM context menu), the snooze clock menu and CustomSnoozeDialog, Settle and Wake,
// all through the host's settle_thread / snooze_thread / unsnooze_thread frames (fake host). Each scene also saves a PNG
// next to the v1 reference renders (~/.cache/goat2/scratch/coding_ui/) for the side-by-side check.
import { expect, test, type Page } from "@playwright/test";
import { homedir } from "node:os";

const OUT = homedir() + "/.cache/goat2/scratch/coding_ui/goat2-renders/";
test.use({ timezoneId: "Asia/Seoul", locale: "en-US", viewport: { width: 1440, height: 900 } });

const list = (page: Page) => page.locator("[data-goat2-thread-list]");
const row = (page: Page, title: string) => list(page).locator("[data-sidebar-row]").filter({ hasText: title }).first();
const menu = (page: Page) => page.locator('[role="menu"]').first();
// A row's render for the side-by-side: its box from the page (the row holds running spinners, so Playwright's element
// stability wait can stall).
async function shootRow(page: Page, locator: ReturnType<Page["locator"]>, name: string) {
  const box = await locator.boundingBox();
  if (!box) throw new Error("row not shown: " + name);
  await page.screenshot({ path: OUT + name, clip: box });
}

async function open(page: Page) {
  await page.clock.setFixedTime(new Date("2026-11-28T15:41:00+09:00"));
  // 1NEM-1: the thread view with a connected fake host (1N65-1 draws the never-connected board).
  await page.goto("/?fake=1NEM-1");
  await expect(row(page, "Fix empty list fallback")).toBeVisible();
}

test("a row's context menu is v1's thread action menu", async ({ page }) => {
  await open(page);
  await row(page, "Fix empty list fallback").click({ button: "right" });
  await expect(menu(page)).toBeVisible();
  // v1's DOM menu draws inside the v1 CSS scope (seam contextMenuPortal.ts), so v1's menu styles apply.
  expect(await menu(page).evaluate((el) => el.parentElement?.matches("body > [data-v1][data-v1-portal]") ?? false)).toBe(true);
  const labels = await page.locator('[role="menuitem"]').allInnerTexts();
  expect(labels.map((l) => l.split("\n")[0]!.trim())).toEqual(["Pin thread", "Settle thread", "Snooze", "Rename thread", "Auto-settle behavior", "Copy", "Project settings", "Archive thread", "Delete"]);
  // No GOAT 2 frame yet: v1's disabled state.
  for (const label of ["Project settings", "Delete"]) await expect(page.getByRole("menuitem", { name: label })).toBeDisabled();
  await page.screenshot({ path: OUT + "goat2-context-menu.png" });
  await page.getByRole("menuitem", { name: "Snooze" }).hover();
  await expect(page.getByRole("menuitem", { name: "Custom…" })).toBeVisible();
  await page.screenshot({ path: OUT + "goat2-context-menu-snooze.png" });
  // The first preset snoozes: the row leaves Priority and waits in the Threads fold. v1's card row has no wake label
  // (v1 draws it on its Snoozed shelf's slim rows); the clock mark waits for the Paper Part 5 boards.
  const preset = page.locator('[role="menu"]').nth(1).getByRole("menuitem").first();
  await preset.click();
  const priority = page.getByTestId("sidebar-priority-header");
  await expect(priority).toContainText("Priority (5)");
  await list(page).locator('[data-sidebar-row="settled-header"], [data-testid="sidebar-settled-header"]').first().click();
  const snoozed = row(page, "Fix empty list fallback");
  await expect(snoozed).toBeVisible();
  await shootRow(page, snoozed, "goat2-snoozed-row.png");
  // v1's menu offers Wake thread for a snoozed thread; it brings the row back to Priority.
  await snoozed.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Wake thread" }).click();
  await expect(priority).toContainText("Priority (6)");
});

test("the clock menu and the custom snooze dialog are v1's", async ({ page }) => {
  await open(page);
  const target = row(page, "Investigate memory leak in worker");
  await shootRow(page, target, "goat2-row.png");
  await target.hover();
  await expect(target.getByRole("button", { name: "Snooze thread" })).toBeVisible();
  await shootRow(page, target, "goat2-row-hover.png");
  await target.getByRole("button", { name: "Snooze thread" }).click();
  await expect(page.getByRole("menuitem", { name: "Custom…" })).toBeVisible();
  await page.screenshot({ path: OUT + "goat2-snooze-menu.png" });
  await page.getByRole("menuitem", { name: "Custom…" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByText("Custom snooze")).toBeVisible();
  await page.screenshot({ path: OUT + "goat2-custom-snooze.png" });
  await dialog.getByRole("button", { name: "Duration" }).click();
  await dialog.getByRole("button", { name: "Snooze", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByTestId("sidebar-priority-header")).toContainText("Priority (5)");
});

test("settling the open thread moves to the next row that stays in the list", async ({ page }) => {
  await open(page);
  await list(page).locator('[data-testid="sidebar-settled-header"]').click();
  const idle = row(page, "Migrate cron jobs to queue");
  await idle.click();
  await expect(list(page).locator('[aria-current="page"]')).toContainText("Migrate cron jobs to queue");
  await idle.hover();
  await idle.getByRole("button", { name: "Settle thread" }).click();
  // v1 planForwardNavigation: the next row outside the settled shelf opens (here Priority's first row).
  await expect(list(page).locator('[aria-current="page"]')).toContainText("Fix flaky auth redirect test");
});

test("a snooze that runs out brings the thread back to Priority with the fold closed, until it is opened", async ({ page }) => {
  await page.clock.install({ time: new Date("2026-11-28T15:41:00+09:00") });
  await page.goto("/?fake=1NEM-1");
  const priority = page.getByTestId("sidebar-priority-header");
  await expect(priority).toContainText("Priority (6)");
  await list(page).locator('[data-testid="sidebar-settled-header"]').click();
  const idle = row(page, "Migrate cron jobs to queue");
  await idle.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Snooze" }).hover();
  await page.getByRole("menuitem", { name: /In 1 hour/ }).click();
  await list(page).locator('[data-testid="sidebar-settled-header"]').click();
  await expect(idle).toHaveCount(0);
  await page.clock.fastForward("01:01:00");
  // v1 threadWokeAt: the wake ranks the thread in Priority (rank 2) though the fold is closed.
  await expect(priority).toContainText("Priority (7)");
  await expect(row(page, "Migrate cron jobs to queue")).toBeVisible();
  await shootRow(page, row(page, "Migrate cron jobs to queue"), "goat2-woke-row.png");
  // Opening it sees the wake; v1's hold keeps the row in Priority while the list stays up, and a reload drops it.
  await row(page, "Migrate cron jobs to queue").click();
  await expect(list(page).locator('[aria-current="page"]')).toContainText("Migrate cron jobs to queue");
  await page.getByRole("button", { name: "New thread" }).click();
  await page.reload();
  await expect(priority).toContainText("Priority (6)");
});

