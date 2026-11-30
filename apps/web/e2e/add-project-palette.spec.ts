import { expect, test } from '@playwright/test';

test('browse a path, complete a folder, and add it', async ({ page }, testInfo) => {
  await page.goto('/?fake=1NEM-1');
  await page.waitForSelector('[data-thread-sidebar-header]');
  await page.evaluate(() => {
    const host = (window as unknown as { __goat2Fake: { browseDirectories: Record<string, unknown> } }).__goat2Fake;
    host.browseDirectories = {
      '~/': { parentPath: '/Users/demo', entries: [{ name: 'Developer', fullPath: '/Users/demo/Developer' }] },
      '~/Developer/': { parentPath: '/Users/demo/Developer', entries: [{ name: 'new-app', fullPath: '/Users/demo/Developer/new-app' }] },
      '~/Developer/new-app/': { parentPath: '/Users/demo/Developer/new-app', entries: [] },
    };
  });
  await page.locator('[data-thread-sidebar-header]').getByRole('button', { name: 'New thread' }).click();
  await page.locator('[data-draft-project-trigger]').click();
  await page.getByRole('option', { name: 'Add project' }).click();
  await expect(page.getByRole('button', { name: /New project/ })).toBeDisabled();
  await page.getByRole('button', { name: /Local folder/ }).click();
  const input = page.getByRole('textbox', { name: 'Folder path' });
  await expect(page.getByRole('button', { name: /Developer/ })).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath('palette.png') });
  await input.fill('~/Dev');
  await input.press('Tab');
  await expect(input).toHaveValue('~/Developer/');
  await expect(page.getByRole('button', { name: /new-app/ })).toBeVisible();
  await input.fill('~/Developer/new-a');
  await input.press('Tab');
  await expect(input).toHaveValue('~/Developer/new-app/');
  await expect.poll(() => page.evaluate(() => (window as unknown as { __goat2Fake: { received: { type: string; partialPath?: string }[] } }).__goat2Fake.received.some((frame) => frame.type === 'browse_directory' && frame.partialPath === '~/Developer/new-app/'))).toBe(true);
  await page.getByRole('button', { name: /Add project/ }).click();
  await expect.poll(() => page.evaluate(() => (window as unknown as { __goat2Fake: { received: { type: string; workspaceRoot?: string }[] } }).__goat2Fake.received.filter((frame) => frame.type === 'open_project_folder').map((frame) => frame.workspaceRoot))).toEqual(['/Users/demo/Developer/new-app']);
  await expect(page.locator('[data-new-thread-hero]').getByRole('heading')).toContainText('new-app');
});

test('shows the demo host refusal and closes on Escape', async ({ page }) => {
  await page.goto('/?fake=1NEM-1');
  await page.waitForSelector('[data-thread-sidebar-header]');
  await page.locator('[data-thread-sidebar-header]').getByRole('button', { name: 'New thread' }).click();
  await page.locator('[data-draft-project-trigger]').click();
  await page.getByRole('option', { name: 'Add project' }).click();
  await page.getByRole('button', { name: /Local folder/ }).click();
  await expect(page.getByRole('alert')).toContainText("Browsing the host's folders is not available in this demo.");
  await page.keyboard.press('Escape');
  await expect(page.getByTestId('command-palette')).not.toBeVisible();
});

test('retries a truncated listing with the typed prefix and handles browse failures', async ({ page }) => {
  await page.goto('/?fake=1NEM-1');
  await page.waitForSelector('[data-thread-sidebar-header]');
  await page.evaluate(() => {
    const host = (window as unknown as { __goat2Fake: { browseDirectories: Record<string, unknown>; browseErrors: Record<string, unknown> } }).__goat2Fake;
    host.browseDirectories = {
      '~/': { parentPath: '/Users/demo', entries: [{ name: 'Alpha', fullPath: '/Users/demo/Alpha' }], truncated: true },
      '~/Fo': { parentPath: '/Users/demo', entries: [{ name: 'Folder', fullPath: '/Users/demo/Folder' }, { name: 'Other', fullPath: '/Users/demo/Other' }] },
    };
    host.browseErrors = {
      '~/missing/': { code: 'not_found', reason: 'path_missing', message: 'missing', retryable: false },
      '~/broken/': { code: 'failed_precondition', reason: 'read_directory_failed', message: 'Could not read directory.', retryable: false },
    };
  });
  await page.locator('[data-thread-sidebar-header]').getByRole('button', { name: 'New thread' }).click();
  await page.locator('[data-draft-project-trigger]').click();
  await page.getByRole('option', { name: 'Add project' }).click();
  await page.getByRole('button', { name: /Local folder/ }).click();
  await expect(page.getByText('Some folders are not shown.')).toBeVisible();
  const input = page.getByRole('textbox', { name: 'Folder path' });
  await input.fill('~/Fo');
  await expect(page.getByRole('button', { name: 'Folder', exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Other', exact: true })).toHaveCount(0);
  await expect.poll(() => page.evaluate(() => (window as unknown as { __goat2Fake: { received: { type: string; partialPath?: string }[] } }).__goat2Fake.received.some((f) => f.type === 'browse_directory' && f.partialPath === '~/Fo'))).toBe(true);
  await input.fill('~/missing/');
  await expect(page.getByText('This folder does not exist on this Mac. Create it first, then add it as a project.')).toBeVisible();
  await expect(page.getByRole('button', { name: /Add project/ })).toBeDisabled();
  await expect(page.getByRole('alert')).toHaveCount(0);
  await input.fill('~/broken/');
  await expect(page.getByRole('alert')).toHaveText('Could not read directory.');
});
