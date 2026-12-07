import { expect, test, type Page } from "@playwright/test";

// Owner report 2026-12-07 (P0): with another machine chosen in Run on, Add project dropped the person back on New chat
// and nothing was added on that machine. The palette offered this machine's sources without saying so, added the
// folder here and switched the draft to This machine. Every Add project entry point must target the chosen machine.
const SHOTS = process.env.GOAT2_SHOTS_DIR ?? "e2e/.results/shots";

type Fake = { __goat2Fake: { received: Array<{ type?: string; machine?: unknown; workspaceRoot?: string; partialPath?: string }> } };

async function openNewChat(page: Page) {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/?fake=machine-picker");
  await page.waitForFunction(() => Boolean((window as unknown as { __goat2Fake?: unknown }).__goat2Fake));
  // The demo opens on the main bot; New thread lives in the Threads screen's sidebar.
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  // The Threads screen loads lazily; the first dev-server compile can take longer than one action timeout.
  await expect(page.locator("[data-thread-sidebar-header]")).toBeVisible({ timeout: 30_000 });
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" }).click();
}

async function newThreadOn(page: Page, machine: string, label: string) {
  await openNewChat(page);
  await page.locator("[data-new-thread-toolbar]").getByLabel("Run on").click();
  await page.locator(`[data-machine-row="${machine}"]`).click();
  await expect(page.locator("[data-new-thread-toolbar]").getByLabel("Run on")).toHaveText(label);
}

const localProjectFrames = (page: Page) =>
  page.evaluate(() => (window as unknown as Fake).__goat2Fake.received.filter((f) => (f.type === "browse_directory" || f.type === "open_project_folder" || f.type === "create_project" || f.type === "clone_project") && !f.machine).length);

test("Add project from the hero on a machine without projects targets that machine and says so in place", async ({ page }) => {
  await newThreadOn(page, "cc-07", "cc-07");
  // cc-07 has no projects: the hero starts there without one and its picker leads with Add project.
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "Add project" }).click();
  const palette = page.getByTestId("command-palette");
  await expect(palette.getByRole("alert")).toContainText("cc-07");
  // This machine's sources are not offered for another machine's draft.
  await expect(palette.getByRole("option", { name: /Local folder/ })).toHaveCount(0);
  // Evidence only: the palette fades in, so the screenshot waits for its opacity to settle.
  await expect.poll(() => palette.evaluate((el) => { let o = 1; for (let n: Element | null = el; n; n = n.parentElement) o *= Number(getComputedStyle(n).opacity); return o; })).toBe(1);
  await page.screenshot({ path: SHOTS + "/remote-add-project-notice.png" });
  await page.keyboard.press("Escape");
  await expect(page.locator("[data-new-thread-toolbar]").getByLabel("Run on")).toHaveText("cc-07");
  expect(await localProjectFrames(page)).toBe(0);
});

test("Add project from the hero picker row, the sidebar and the palette command target the chosen machine", async ({ page }) => {
  await newThreadOn(page, "studio-node", "Mac Studio");
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "Add project" }).click();
  const palette = page.getByTestId("command-palette");
  await expect(palette.getByRole("alert")).toContainText("Mac Studio");
  await page.keyboard.press("Escape");
  // The sidebar's project scope menu leads with Add project (v1 SidebarProjectScopeFilter).
  await page.getByRole("combobox", { name: "Filter threads by project" }).click();
  await page.getByRole("option", { name: "Add project" }).click();
  await expect(palette.getByRole("alert")).toContainText("Mac Studio");
  await page.keyboard.press("Escape");
  await page.keyboard.press("ControlOrMeta+KeyK");
  await palette.getByRole("combobox").fill("Add project");
  await palette.getByRole("option", { name: "Add project", exact: true }).click();
  await expect(palette.getByRole("alert")).toContainText("Mac Studio");
  await page.keyboard.press("Escape");
  await expect(page.locator("[data-new-thread-toolbar]").getByLabel("Run on")).toHaveText("Mac Studio");
  expect(await localProjectFrames(page)).toBe(0);
});

test("Add project on This machine still opens this machine's sources", async ({ page }) => {
  await openNewChat(page);
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "Add project" }).click();
  const palette = page.getByTestId("command-palette");
  await expect(palette.getByRole("option", { name: /Local folder/ })).toBeVisible();
  await expect(palette.getByRole("alert")).toHaveCount(0);
});
