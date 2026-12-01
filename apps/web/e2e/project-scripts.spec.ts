import { expect, test } from "@playwright/test";

test("project actions add, edit, and delete through the host", async ({ page }) => {
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator("[data-thread-sidebar-header]")).toBeVisible();
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { world: { projects: unknown[] }; projectSubs: Set<string>; emit: (f: unknown) => void } }).__goat2Fake;
    const at = "2026-11-29T00:00:00Z";
    fake.world.projects = [{ id: "api-server", title: "api-server", workspaceRoot: "/Users/you/api-server", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }];
    for (const subId of fake.projectSubs) fake.emit({ type: "projects", subId, projects: fake.world.projects });
  });
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await page.getByRole("button", { name: "Add project script" }).click();
  const dialog = page.getByRole("dialog", { name: "Add Action" });
  await dialog.getByLabel("Name", { exact: true }).fill("Build");
  await dialog.getByLabel("Command", { exact: true }).fill("pnpm build");
  await dialog.getByText("Run automatically on worktree creation").click();
  await page.screenshot({ path: "e2e/out/project-scripts-editor.png" });
  await dialog.getByRole("button", { name: "Save action" }).click();
  await expect(dialog).toHaveCount(0);
  await expect.poll(() =>
    page.evaluate(() => {
      const fake = (window as unknown as { __goat2Fake: { world: { projects: { scripts: unknown[] }[] } } }).__goat2Fake;
      return fake.world.projects[0]?.scripts;
    }),
  ).toMatchObject([{ name: "Build", runOnWorktreeCreate: true }]);
  await page.getByRole("button", { name: "Script actions" }).click();
  await page.getByRole("menuitem", { name: /Build/ }).hover();
  await page.getByRole("button", { name: "Edit Build" }).click();
  const edit = page.getByRole("dialog", { name: "Edit Action" });
  await edit.getByLabel("Command", { exact: true }).fill("pnpm test");
  await edit.getByRole("button", { name: "Save changes" }).click();
  await expect.poll(() =>
    page.evaluate(() => {
      const fake = (window as unknown as { __goat2Fake: { world: { projects: { scripts: { command?: string }[] }[] } } }).__goat2Fake;
      return fake.world.projects[0]?.scripts[0]?.command;
    }),
  ).toBe("pnpm test");
  await page.getByRole("button", { name: "Script actions" }).click();
  await page.getByRole("menuitem", { name: /Build/ }).hover();
  await page.getByRole("button", { name: "Edit Build" }).click();
  await page.getByRole("dialog", { name: "Edit Action" }).getByRole("button", { name: "Delete", exact: true }).click();
  await page.getByRole("button", { name: "Delete action" }).click();
  await expect.poll(() =>
    page.evaluate(() => {
      const fake = (window as unknown as { __goat2Fake: { world: { projects: { scripts: unknown[] }[] } } }).__goat2Fake;
      return fake.world.projects[0]?.scripts;
    }),
  ).toEqual([]);
});
