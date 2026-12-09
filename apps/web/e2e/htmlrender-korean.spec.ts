// The html.render card (an agent page published with goat html.render) speaks the reader's language like live-html
// visuals do: in Korean its full-screen control and the full-screen dialog's controls are Korean, in Light and Dark.
import { expect, test, type Page } from "@playwright/test";

async function chooseKorean(page: Page) {
  await page.goto("/?fake=settings-general");
  const language = page.locator('[data-settings-page="general"] #language');
  await language.getByRole("combobox").click();
  await page.getByRole("option", { name: "한국어", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("lang", "ko");
}

for (const scheme of ["light", "dark"] as const) {
  test(`html.render card controls are Korean (${scheme})`, async ({ page }) => {
    await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.emulateMedia({ colorScheme: scheme });
    await chooseKorean(page);
    await page.goto("/?fake=v1-html-render");
    const timeline = page.locator("[data-timeline]");
    const frame = timeline.locator('iframe[title="Sidebar flicker report"]');
    await expect(frame.contentFrame().locator("#t")).toHaveText("Sidebar flicker report");

    const fullScreen = timeline.getByRole("button", { name: "전체 화면으로 열기" });
    await expect(fullScreen).toHaveCount(1);
    await expect(timeline.getByRole("button", { name: "Open full screen" })).toHaveCount(0);
    await frame.scrollIntoViewIfNeeded();
    await fullScreen.hover();
    await expect(page.getByText("전체 화면으로 열기", { exact: true }).last()).toBeVisible();
    await page.screenshot({ path: `e2e/.results/htmlrender-ko-${scheme}.png` });

    await fullScreen.click();
    const dialog = page.getByRole("dialog");
    await expect(dialog.getByRole("button", { name: "닫기" })).toBeVisible();
    await expect(dialog.getByRole("button", { name: "축소", exact: true })).toBeVisible();
    await expect(dialog.getByRole("button", { name: "확대", exact: true })).toBeVisible();
    await expect(dialog.getByRole("button", { name: "확대/축소 초기화" })).toBeVisible();
    await expect(dialog).toHaveAccessibleName("Sidebar flicker report 확대 미리보기");
    await page.screenshot({ path: `e2e/.results/htmlrender-ko-dialog-${scheme}.png` });
  });
}
