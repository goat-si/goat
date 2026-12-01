// Lane P5-U: the row menu's Snooze › Custom… opens v1's CustomSnoozeDialog (lifted verbatim) and snoozes to the chosen
// time through the host's snooze_thread; Cancel sends nothing. Each scene saves a render next to the v1 reference
// renders (~/.cache/goat2/scratch/coding_ui/) for the side-by-side check.
import { expect, test, type Page } from "@playwright/test";
import { homedir } from "node:os";

const OUT = homedir() + "/.cache/goat2/scratch/coding_ui/goat2-renders/";
const NOW = new Date("2026-11-28T15:41:00+09:00");
test.use({ timezoneId: "Asia/Seoul", locale: "en-US", viewport: { width: 1440, height: 900 } });

const received = (page: Page, type: string) =>
  page.evaluate((t) => (window as unknown as { __goat2Fake: { received: Array<{ type: string } & Record<string, unknown>> } }).__goat2Fake.received.filter((f) => f.type === t), type);

async function openCustom(page: Page, narrow = false) {
  await page.clock.setFixedTime(NOW);
  await page.goto("/?fake=1NEM-1");
  // Below 768 px the sidebar starts collapsed and opens as an overlay drawer (Neon G23, 30b71c05d86).
  if (narrow) await page.getByRole("button", { name: "Toggle main sidebar" }).click();
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  const row = page.locator('[data-sidebar-row="goat2-local:t-copy"]').first();
  await row.click({ button: "right" });
  // v1's DOM menu draws inside the v1 CSS scope (seam contextMenuPortal.ts), so v1's menu styles apply.
  const menu = page.locator('[role="menu"]').first();
  expect(await menu.evaluate((el) => el.parentElement?.matches("body > [data-v1][data-v1-portal]") ?? false)).toBe(true);
  await page.getByRole("menuitem", { name: "Snooze" }).hover();
  await page.screenshot({ path: OUT + "goat2-context-menu-snooze.png" });
  await page.getByRole("menuitem", { name: "Custom…" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByText("Custom snooze")).toBeVisible();
  return dialog;
}

test("Snooze › Custom… opens v1's dialog and snoozes to the chosen duration", async ({ page }) => {
  const dialog = await openCustom(page);
  await page.screenshot({ path: OUT + "goat2-custom-snooze.png" });
  // v1's default: Date and time, an hour from now.
  await expect(dialog.getByRole("button", { name: "Date and time" })).toHaveAttribute("aria-pressed", "true");
  await dialog.getByRole("button", { name: "Duration" }).click();
  await dialog.getByRole("button", { name: "Snooze", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  // v1 default duration: 2 hours from now (resolveCustomSnooze).
  const sent = await received(page, "snooze_thread");
  expect(sent).toEqual([expect.objectContaining({ threadId: "t-copy" })]);
  expect(Date.parse(String(sent[0]!.snoozedUntil))).toBe(NOW.getTime() + 2 * 3_600_000);
});

test("Cancel closes v1's dialog without snoozing", async ({ page }) => {
  // v1's reference render is 600 x 700 (v1's narrow sheet layout); this one matches it for the side-by-side.
  await page.setViewportSize({ width: 600, height: 700 });
  const dialog = await openCustom(page, true);
  await page.screenshot({ path: OUT + "goat2-custom-snooze-600.png" });
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toHaveCount(0);
  expect(await received(page, "snooze_thread")).toEqual([]);
});

