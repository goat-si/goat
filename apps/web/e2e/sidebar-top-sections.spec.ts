import { expect, test, type Page } from "@playwright/test";

async function projects(page: Page) {
  await page.goto("/?fake=1NEM-1");
  await page.locator("[data-sidebar-row]").first().waitFor();
  if (!await page.locator('[data-sidebar-view="projects"]').count()) {
    await page.locator("[data-sidebar-organize-trigger]").first().click();
    await page.locator('[data-organize-section="group-by"]').click();
    await page.locator('[data-organize-group="project"]').click();
    await page.keyboard.press("Escape");
  }
  await expect(page.locator('[data-sidebar-view="projects"]')).toBeVisible();
}

test("top sections keep project rows, persist order and folds, and release members safely", async ({ page }) => {
  await projects(page);
  const section = page.locator("[data-top-section]");
  const member = (id: string) => page.locator('[data-top-member="' + id + '"]');
  const original = (id: string) => page.locator('[data-sidebar-row="goat2-local:' + id + '"]');
  const item = (label: string) => page.locator("[data-context-menu]").getByText(label, { exact: true });
  const name = async (title: string) => {
    const field = page.locator("[data-top-name]");
    await field.fill(title);
    await field.press("Enter");
  };
  const assign = async (id: string, title: string) => {
    await original(id).click({ button: "right" });
    await item("Move").hover();
    await item("Add to section").hover();
    await item(title).click();
  };
  const action = async (title: string) => {
    await section.last().locator("[data-top-menu]").click();
    await item(title).click();
  };
  await page.locator("[data-top-new]").click();
  await page.locator("[data-top-name]").fill("   ");
  await expect(page.getByRole("button", { name: "Save", exact: true })).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(section).toHaveCount(0);
  await page.locator("[data-top-new]").click();
  await name("Release");
  await assign("t-billing", "Release");
  await assign("t-auth", "Release");
  await expect(section.first().locator("[data-top-member]")).toHaveCount(2);
  await expect(original("t-auth")).toBeVisible();
  await expect(original("t-billing")).toBeVisible();
  await assign("t-copy", "New section");
  await name("Later");
  await action("Rename");
  await name("Backlog");
  await action("Move up");
  await expect(section.first()).toContainText("Backlog");
  await section.first().locator("[data-top-toggle]").click();
  await page.locator("[data-top-visibility]").click();
  await expect(original("t-auth")).toHaveCount(0);
  await projects(page);
  await expect(section.first()).toContainText("Backlog");
  await expect(section.first().locator("[data-top-toggle]")).toHaveAttribute("aria-expanded", "false");
  await expect(member("t-copy")).toHaveCount(0);
  await expect(member("t-auth")).toBeVisible();
  await expect(original("t-auth")).toHaveCount(0);
  await member("t-auth").click();
  await expect(member("t-auth")).toHaveAttribute("aria-current", "page");
  await member("t-auth").click({ button: "right" });
  await item("Move").hover();
  await item("Add to section").hover();
  await item("Remove from Release").click();
  await expect(original("t-auth")).toBeVisible();
  await expect(member("t-auth")).toHaveCount(0);
  await action("Delete section");
  const confirm = page.getByRole("alertdialog");
  await confirm.getByRole("button", { name: "Cancel" }).click();
  await expect(member("t-billing")).toBeVisible();
  await expect(confirm).toBeHidden();
  await action("Delete section");
  await confirm.getByRole("button", { name: "Confirm" }).click();
  await expect(section).toHaveCount(1);
  await expect(original("t-billing")).toBeVisible();
  await page.locator("[data-top-visibility]").click();
  await expect(original("t-copy")).toBeVisible();
});
