import { test, expect } from '@playwright/test';

test('capture runtime localization screens', async ({ page }) => {
  for (const scheme of ['light', 'dark'] as const) {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    for (const width of [768, 1440]) {
      await page.setViewportSize({ width, height: 900 });
      await page.goto('/?fake=settings-general');
      await page.locator('[data-settings-page="general"] #language').getByRole('combobox').click();
      await page.getByRole('option', { name: '한국어', exact: true }).click();
      await expect(page.locator('html')).toHaveAttribute('lang', 'ko');
      for (const [name, scene] of [['bot', '2R-1'], ['thread', '1NEM-1']]) {
        await page.goto('/?fake=' + scene);
        await expect(page.locator('html')).toHaveAttribute('lang', 'ko');
        await page.screenshot({ path: `${process.env.UX_SHOT_DIR}/${process.env.UX_PHASE}-${name}-${scheme}-${width}.png` });
      }
    }
  }
});
