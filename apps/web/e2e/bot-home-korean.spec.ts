// UX audit (docs/design/ux-bug-audit-plan.md): with the UI in Korean, bot home still showed English: the decision
// dock's placeholder "Choose an option above" (decoded to its English source instead of resolved), the background
// banner's "Details" (GOAT 1 hard-coded it although its catalog translates the word), and "Yesterday" / "3:41 PM" in the
// bot list (formatted as en-US). Korean is chosen the way a person does it, in Settings > General > Language.
import { expect, test, type Page } from "@playwright/test";

async function chooseKorean(page: Page) {
  await page.goto("/?fake=settings-general");
  const language = page.locator('[data-settings-page="general"] #language');
  await language.getByRole("combobox").click();
  await page.getByRole("option", { name: "한국어", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("lang", "ko");
}

test("bot home in Korean: decision placeholder, background Details and the bot list's day are Korean", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.clock.setFixedTime(new Date(2026, 10, 30, 15, 41, 0));
  await chooseKorean(page);
  await page.goto("/?fake=2R-1");
  await expect(page.locator("html")).toHaveAttribute("lang", "ko");
  // GOAT 1's own Korean for these words (apps/web/src/i18n/lifted-translations/ko.json).
  await expect(page.getByText("위에서 선택지를 고르세요")).toBeVisible();
  await expect(page.getByText("Choose an option above")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "세부 정보" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Details", exact: true })).toHaveCount(0);
  await expect(page.getByText("어제", { exact: true }).first()).toBeVisible();
  await expect(page.getByText("Yesterday", { exact: true })).toHaveCount(0);
});

test("bot home in English keeps its English words", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.clock.setFixedTime(new Date(2026, 10, 30, 15, 41, 0));
  await page.goto("/?fake=2R-1");
  await expect(page.getByText("Choose an option above")).toBeVisible();
  await expect(page.getByRole("button", { name: "Details", exact: true })).toBeVisible();
  await expect(page.getByText("Yesterday", { exact: true }).first()).toBeVisible();
});

test("the background work dialog in Korean: its title", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.clock.setFixedTime(new Date(2026, 10, 30, 15, 41, 0));
  await chooseKorean(page);
  await page.goto("/?fake=2R-1");
  await page.getByRole("button", { name: "세부 정보" }).first().click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "백그라운드 작업" })).toBeVisible();
  await expect(dialog.getByText("Background work")).toHaveCount(0);
  await page.screenshot({ path: process.env.UX_SHOT_DIR ? process.env.UX_SHOT_DIR + "/bg-dialog-ko.png" : test.info().outputPath("bg-dialog-ko.png") });
});

