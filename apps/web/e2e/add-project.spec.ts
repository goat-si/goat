// Lane P5-U, gap G4 / standalone S2: Add project. v1's hero and sidebar ask through the command palette bus; GOAT 2 picks
// a folder in the palette, sends open_project_folder and opens the project's latest open thread
// or a new thread in it (v1 CommandPalette.tsx:1870-1975).
import { expect, test, type Page } from "@playwright/test";

const received = (page: Page, type: string) =>
  page.evaluate((t) => (window as unknown as { __goat2Fake: { received: Array<{ type: string } & Record<string, unknown>> } }).__goat2Fake.received.filter((f) => f.type === t), type);

async function open(page: Page) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.goto("/?fake=1NEM-1");
  await page.waitForSelector("[data-thread-sidebar-header]");
}
const choosePath = (page: Page, folder: string | null) => page.evaluate((f) => { (window as unknown as { __nextPick: string | null }).__nextPick = f; }, folder);
async function addProjectFromHero(page: Page) {
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" }).click();
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "Add project" }).click();
  const palette = page.getByTestId("command-palette");
  await palette.getByRole("option", { name: /Local folder/ }).click();
  const folder = await page.evaluate(() => (window as unknown as { __nextPick?: string | null }).__nextPick ?? "");
  if (folder) { await palette.getByRole("combobox").fill(folder); await palette.getByRole("button", { name: /^(Create & )?Add/ }).click(); }
  else await page.keyboard.press("Escape");
}

test("a new folder becomes a project and the new thread starts in it", async ({ page }) => {
  await open(page);
  await choosePath(page, "/Users/demo/Developer/new-app");
  await addProjectFromHero(page);
  await expect.poll(() => received(page, "open_project_folder")).toEqual([expect.objectContaining({ workspaceRoot: "/Users/demo/Developer/new-app" })]);
  // v1's draft hero names the new project; sending starts the thread in its folder.
  await expect(page.locator("[data-new-thread-hero]").getByRole("heading")).toContainText("new-app");
  await page.getByLabel("Message", { exact: true }).fill("hello");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() => received(page, "start_thread")).toEqual([expect.objectContaining({ cwd: "/Users/demo/Developer/new-app" })]);
});

test("a folder that already is a project opens its latest open thread", async ({ page }) => {
  await open(page);
  // The demo host knows api-server as a project (its threads carry projectId "api-server").
  await page.evaluate(() => {
    const at = "2026-11-28T06:00:00.000Z";
    (window as unknown as { __goat2Fake: { world: { projects?: unknown[] } } }).__goat2Fake.world.projects = [
      { id: "api-server", title: "api-server", workspaceRoot: "/Users/you/api-server", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null },
    ];
  });
  await choosePath(page, "/Users/you/api-server");
  await addProjectFromHero(page);
  await expect.poll(() => received(page, "open_project_folder")).toHaveLength(1);
  // v1: the project's latest open thread opens (api-server's newest is "Refactor billing webhooks").
  await expect(page.locator("[data-new-thread-hero]")).toHaveCount(0);
  await expect(page.locator("[data-sidebar-row][aria-current='page']")).toContainText("Refactor billing webhooks");
  expect(await received(page, "start_thread")).toEqual([]);
});

test("closing the palette sends nothing; the sidebar's Add project asks the same way", async ({ page }) => {
  await open(page);
  await choosePath(page, null);
  await addProjectFromHero(page);
  await page.waitForTimeout(300);
  expect(await received(page, "open_project_folder")).toEqual([]);
  // With a project listed, the sidebar header shows v1's project filter, whose menu has Add project too.
  await choosePath(page, "/Users/demo/Developer/new-app");
  await addProjectFromHero(page);
  await expect.poll(() => received(page, "open_project_folder")).toHaveLength(1);
  await choosePath(page, "/Users/demo/Developer/other-app");
  await page.getByLabel("Filter threads by project", { exact: true }).click();
  await page.getByRole("option", { name: "Add project" }).click();
  const sidebarPalette = page.getByTestId("command-palette");
  await sidebarPalette.getByRole("option", { name: /Local folder/ }).click();
  await sidebarPalette.getByRole("combobox").fill("/Users/demo/Developer/other-app");
  await sidebarPalette.getByRole("button", { name: /^(Create & )?Add/ }).click();
  await expect.poll(() => received(page, "open_project_folder")).toEqual([
    expect.objectContaining({ workspaceRoot: "/Users/demo/Developer/new-app" }),
    expect.objectContaining({ workspaceRoot: "/Users/demo/Developer/other-app" }),
  ]);
});


test("additional folders belong to one new chat and leave the project catalog alone", async ({ page }) => {
  await open(page);
  await page.evaluate(() => {
    const results = [["/Users/demo/Developer/main", "/work/service", "/work/docs", "/work/docs"], []];
    window.goat2Desktop = {
      platform: "darwin",
      revealWindow: async () => {},
      setNotificationBadge: async () => {},
      pickFolders: async () => results.shift() ?? [],
    };
  });
  await choosePath(page, "/Users/demo/Developer/main");
  await addProjectFromHero(page);
  await page.getByRole("button", { name: "Additional folders" }).click();
  const browse = page.getByRole("button", { name: "Browse…" });
  await browse.click();
  await expect(page.getByRole("checkbox", { name: "/work/service" })).toBeChecked();
  await browse.click();
  await expect(page.getByRole("checkbox", { name: "/work/docs" })).toBeChecked();
  await page.getByRole("checkbox", { name: "/work/docs" }).click();
  await expect(page.getByRole("checkbox", { name: "/work/docs" })).toHaveCount(0);
  await page.getByRole("textbox", { name: "Folder path" }).fill("/work/design files");
  await page.getByRole("button", { name: "Add", exact: true }).click();
  await page.keyboard.press("Escape");
  const message = page.getByLabel("Message", { exact: true });
  await message.fill("Use these folders together");
  await message.press("Enter");
  await expect.poll(() => received(page, "start_thread")).toEqual([expect.objectContaining({
    cwd: "/Users/demo/Developer/main",
    additionalWorkspaceRoots: ["/work/service", "/work/design files"],
  })]);
  expect(await received(page, "open_project_folder")).toHaveLength(1);
  await expect(page.locator("[data-new-thread-hero]")).toHaveCount(0);
  const details = page.locator("[data-thread-details-panel]");
  if (!(await details.isVisible())) {
    await page.getByRole("button", { name: "Toggle thread details panel" }).click();
  }
  await expect(details.getByText("/work/service", { exact: true })).toBeVisible();
  await expect(details.getByText("/work/design files", { exact: true })).toBeVisible();
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" }).click();
  await expect(page.getByRole("button", { name: "Additional folders" })).toHaveText("Additional folders");
});

test("a renderer restart restores the unsent message and working folders together", async ({ page }) => {
  await open(page);
  const newChat = page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" });
  await newChat.click();
  const folders = page.getByRole("button", { name: /^Additional folders/ });
  await folders.click();
  await page.getByRole("textbox", { name: "Folder path" }).fill("/work/backend");
  await page.getByRole("button", { name: "Add", exact: true }).click();
  await page.keyboard.press("Escape");
  const message = page.getByRole("textbox", { name: "Message", exact: true });
  await message.fill("Keep this unsent 초안");
  await page.reload();
  await newChat.click();
  await expect(message).toHaveText("Keep this unsent 초안");
  await folders.click();
  await expect(page.getByRole("checkbox", { name: "/work/backend" })).toBeChecked();
  expect(await received(page, "start_thread")).toHaveLength(0);
});
