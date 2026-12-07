import { expect, test, type Page } from '@playwright/test';

async function chooseKorean(page: Page) {
  await page.goto('/?fake=settings-general');
  const language = page.locator('[data-settings-page="general"] #language');
  await language.getByRole('combobox').click();
  await page.getByRole('option', { name: '한국어', exact: true }).click();
  await expect(page.locator('html')).toHaveAttribute('lang', 'ko');
}

test('bot home localizes the request notice', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await chooseKorean(page);
  await page.goto('/?fake=2R-1');
  await expect(page.getByText('질문: Merge PR #7712 into main? · 대기 중')).toBeVisible();
});

test('bot home preserves the host routine notice', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await chooseKorean(page);
  await page.goto('/?fake=2R-1');
  await expect(page.getByText('Routine On PR opened ran')).toBeVisible();
});

test('thread work activity is localized', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await chooseKorean(page);
  await page.goto('/?fake=1NEM-1');
  await expect(page.getByText('bun 실행 중', { exact: true })).toBeVisible();
});

test('bot home localizes the waiting frame', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await chooseKorean(page);
  await page.goto('/?fake=2R-1');
  await expect(page.getByText('대기 중 · Fix empty list fallback', { exact: true })).toBeVisible();
});

test('thread work summary is localized', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await chooseKorean(page);
  await page.goto('/?fake=1NEM-1');
  await expect(page.getByText('도구 1개 사용, 파일 1개 변경 및 명령 2개 실행', { exact: true })).toBeVisible();
});
