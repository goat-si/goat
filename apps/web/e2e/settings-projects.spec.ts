import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";

const received = (page: Page, type: string) => page.evaluate((t) => (window as unknown as { __goat2Fake: { received: Array<{ type: string } & Record<string, unknown>> } }).__goat2Fake.received.filter((f) => f.type === t), type);

async function open(page: Page) {
  await page.goto('/?fake=settings-general');
  await page.evaluate(() => {
    // The projects feed is already open by now (the shell subscribes at load), so the demo host pushes the change.
    const fake = (window as unknown as { __goat2Fake: { replaceProjects: (projects: unknown[]) => void } }).__goat2Fake;
    fake.replaceProjects(['web-dashboard', 'api-server'].map((id) => ({ id, title: id, workspaceRoot: `/Users/demo/${id}`, defaultModelSelection: null, scripts: [], createdAt: '2026-11-28T00:00:00Z', updatedAt: '2026-11-28T00:00:00Z', deletedAt: null })));
  });
  await page.getByRole('button', { name: 'Projects', exact: true }).click();
  await expect(page.locator('[data-settings-page=projects]')).toBeVisible();
  await expect(page.getByLabel('Project', { exact: true })).toContainText('web-dashboard');
}

test('projects rename, archive and restore from the live feed', async ({ page }) => {
  await open(page);
  await page.getByLabel('Project', { exact: true }).selectOption('web-dashboard');
  mkdirSync('e2e/out', { recursive: true });
  await page.screenshot({ path: 'e2e/out/settings-projects.png' });
  await page.getByLabel('Project name').fill('Dashboard');
  await page.getByLabel('Project name').press('Enter');
  await expect(page.getByRole('heading', { name: 'Dashboard' })).toBeVisible();
  expect(await received(page, 'update_project')).toEqual(expect.arrayContaining([expect.objectContaining({ projectId: 'web-dashboard', title: 'Dashboard' })]));
  await page.getByRole('button', { name: 'Archive', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Unarchive' })).toBeVisible();
  await expect(page.getByLabel('Project', { exact: true })).toContainText('Dashboard (Archived)');
  await page.getByRole('button', { name: 'Unarchive' }).click();
  await expect(page.getByRole('button', { name: 'Archive', exact: true })).toBeVisible();
});

test('removal is confirmed before the host deletes project and threads', async ({ page }) => {
  await open(page);
  await page.getByLabel('Project', { exact: true }).selectOption('web-dashboard');
  await page.getByRole('button', { name: 'Remove', exact: true }).click();
  await expect(page.getByText('Remove project "web-dashboard" and delete its threads?', { exact: false })).toBeVisible();
  expect(await received(page, 'delete_project')).toHaveLength(0);
  await page.getByRole('alertdialog').getByRole('button', { name: /cancel/i }).click();
  expect(await received(page, 'delete_project')).toHaveLength(0);
  await page.getByRole('button', { name: 'Remove', exact: true }).click();
  await page.getByRole('alertdialog').getByRole('button', { name: /confirm|remove|delete/i }).click();
  await expect(page.getByLabel('Project', { exact: true })).not.toContainText('web-dashboard');
  expect(await received(page, 'delete_project')).toEqual(expect.arrayContaining([expect.objectContaining({ projectId: 'web-dashboard', force: true })]));
});

test('host refusal is shown and the original name remains', async ({ page }) => {
  await open(page);
  await page.getByLabel('Project', { exact: true }).selectOption('web-dashboard');
  await page.evaluate(() => { (window as unknown as { __goat2Fake: { world: { projectsRefused: string } } }).__goat2Fake.world.projectsRefused = 'offline'; });
  await page.getByLabel('Project name').fill('New name');
  await page.getByLabel('Project name').press('Enter');
  await expect(page.getByText('Projects are not available yet.')).toBeVisible();
  await expect(page.getByLabel('Project name')).toHaveValue('web-dashboard');
});

test('project model is saved and reset through the host', async ({ page }) => {
  await open(page);
  await page.getByLabel('Project', { exact: true }).selectOption('web-dashboard');
  await page.getByRole('button', { name: /Project model:/ }).click();
  await page.getByRole('dialog', { name: 'Choose a model' }).getByRole('group', { name: 'Codex · Personal' }).getByRole('button', { name: 'GPT-6.1 Terra', exact: true }).click();
  await expect(page.getByRole('button', { name: /Project model: gpt-6.1-terra/ })).toBeVisible();
  expect(await received(page, 'update_project')).toEqual(expect.arrayContaining([expect.objectContaining({ projectId: 'web-dashboard', defaultModelSelection: expect.objectContaining({ model: 'gpt-6.1-terra' }) })]));
  await page.getByRole('button', { name: 'Reset' }).click();
  await expect(page.getByRole('button', { name: 'Reset' })).toHaveCount(0);
  expect(await received(page, 'update_project')).toEqual(expect.arrayContaining([expect.objectContaining({ projectId: 'web-dashboard', defaultModelSelection: null })]));
});

test('the desktop bridge reveals the project folder', async ({ page }) => {
  await page.addInitScript(() => {
    const w = window as unknown as { goat2Desktop: { platform: string; setNotificationBadge: () => Promise<void>; revealInFinder: (path: string) => Promise<void> }; revealed?: string };
    w.goat2Desktop = { platform: 'darwin', setNotificationBadge: async () => {}, revealInFinder: async (path) => { w.revealed = path; } };
  });
  await open(page);
  await page.getByLabel('Project', { exact: true }).selectOption('web-dashboard');
  await page.getByRole('button', { name: 'Open in Finder' }).click();
  expect(await page.evaluate(() => (window as unknown as { revealed?: string }).revealed)).toBe('/Users/demo/web-dashboard');
});
