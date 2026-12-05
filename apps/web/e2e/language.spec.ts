// P6-I: Settings > General > Language (GOAT 1's selector, just above Time format) switches the lifted v1 surfaces to
// the chosen catalog, keeps the choice across a reload, and System default / English bring English back.
import { expect, test, type Page } from "@playwright/test";

const general = (page: Page) => page.locator('[data-settings-page="general"]');
const languageRow = (page: Page) => general(page).locator("#language");

async function open(page: Page) {
  await page.clock.setFixedTime(new Date(2026, 10, 30, 15, 41, 0));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=settings-general");
}

async function choose(page: Page, option: string) {
  await languageRow(page).getByRole("combobox").click();
  await page.getByRole("option", { name: option, exact: true }).click();
  await expect(languageRow(page).getByRole("combobox")).toContainText(option);
}

test("Language switches the UI to Korean, keeps it on reload, and English brings English back", async ({ page }) => {
  await open(page);
  // v1's place: the row right above Time format.
  await expect(general(page).locator("#language + #time-format, #language ~ #time-format").first()).toBeVisible();
  await expect(languageRow(page)).toContainText("Language");
  await expect(languageRow(page)).toContainText("System default follows your browser or OS language.");
  await expect(languageRow(page).getByRole("combobox")).toContainText("English");
  await expect(general(page).getByRole("combobox", { name: "Tool calls in chat" })).toContainText("Show all");
  await page.screenshot({ path: "e2e/.results/language-en.png" });

  await choose(page, "한국어");
  await expect(page.locator("html")).toHaveAttribute("lang", "ko");
  await expect(languageRow(page)).toContainText("언어");
  await expect(languageRow(page)).not.toContainText("System default follows your browser or OS language.");
  // The lifted v1 row (ToolCallVisibilityRow), its title included, is translated too; GOAT 2's own strings follow
  // (language-9.spec.ts).
  await expect(general(page).getByRole("combobox", { name: "채팅의 도구 호출" })).toContainText("모두 표시");
  await page.screenshot({ path: "e2e/.results/language-ko.png" });

  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("lang", "ko");
  await expect(languageRow(page).getByRole("combobox")).toContainText("한국어");

  await choose(page, "English");
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await expect(languageRow(page)).toContainText("System default follows your browser or OS language.");
  await expect(general(page).getByRole("combobox", { name: "Tool calls in chat" })).toContainText("Show all");
});
