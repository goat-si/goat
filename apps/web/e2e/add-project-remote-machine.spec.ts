import { expect, test, type Page } from "@playwright/test";

// Owner report 2026-12-07 (P0): with another machine chosen in Run on, Add project dropped the person back on New chat
// and nothing was added on that machine. The palette offered this machine's sources without saying so, added the
// folder here and switched the draft to This machine. Now every Add project entry point works on the Run on machine:
// its folders, a project made there, New chat still on it with the project selected; an older machine says so in place.
const SHOTS = process.env.GOAT2_SHOTS_DIR ?? "e2e/.results/shots";

type Frame = { type?: string; machine?: { nodeId?: string }; workspaceRoot?: string; partialPath?: string; createWorkspaceRootIfMissing?: boolean };
type Fake = { __goat2Fake: { received: Frame[] } };

async function openNewChat(page: Page) {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/?fake=machine-picker");
  await page.waitForFunction(() => Boolean((window as unknown as { __goat2Fake?: unknown }).__goat2Fake));
  // The demo opens on the main bot; New chat lives in the Threads screen's sidebar (loaded lazily).
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await expect(page.locator("[data-thread-sidebar-header]")).toBeVisible({ timeout: 30_000 });
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" }).click();
}

async function newThreadOn(page: Page, machine: string, label: string) {
  await openNewChat(page);
  await page.locator("[data-new-thread-toolbar]").getByLabel("Run on").click();
  await page.locator(`[data-machine-row="${machine}"]`).click();
  await expect(page.locator("[data-new-thread-toolbar]").getByLabel("Run on")).toHaveText(label);
}

const received = (page: Page) => page.evaluate(() => (window as unknown as Fake).__goat2Fake.received);
const localProjectFrames = async (page: Page) =>
  (await received(page)).filter((f) => ["browse_directory", "open_project_folder", "create_project", "clone_project"].includes(f.type ?? "") && !f.machine);

/** The palette fades in: screenshots wait for its opacity to settle (evidence only). */
async function settled(page: Page) {
  const palette = page.getByTestId("command-palette");
  await expect.poll(() => palette.evaluate((el) => { let o = 1; for (let n: Element | null = el; n; n = n.parentElement) o *= Number(getComputedStyle(n).opacity); return o; })).toBe(1);
}

test("Add project on a machine without projects browses that machine, adds the folder there and stays on it", async ({ page }) => {
  await newThreadOn(page, "cc-07", "cc-07");
  // cc-07 has no projects: the hero starts there without one and its picker leads with Add project.
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "Add project" }).click();
  const palette = page.getByTestId("command-palette");
  await expect(palette.getByText("Add project on cc-07")).toBeVisible();
  // Its folders only: cloning stays on this machine's host for now, so no clone sources are offered for cc-07.
  await expect(palette.getByRole("option", { name: /Git URL/ })).toHaveCount(0);
  await settled(page);
  await page.screenshot({ path: SHOTS + "/remote-add-project-sources.png" });
  await palette.getByRole("option", { name: /Local folder/ }).click();
  const input = palette.getByRole("combobox");
  await input.fill("~/Developer/");
  await expect(palette.getByRole("option", { name: "api", exact: true })).toBeVisible();
  await settled(page);
  await page.screenshot({ path: SHOTS + "/remote-add-project-browse.png" });
  await input.fill("~/Developer/api/");
  await palette.getByRole("button", { name: /^(Create & )?Add/ }).click();
  await expect(palette).not.toBeVisible();
  // New chat stays on cc-07, in the project just added there.
  await expect(page.locator("[data-new-thread-toolbar]").getByLabel("Run on")).toHaveText("cc-07");
  await expect(page.locator("[data-new-thread-hero]").getByRole("heading")).toContainText("api");
  await page.screenshot({ path: SHOTS + "/remote-add-project-added.png" });
  const opens = (await received(page)).filter((f) => f.type === "open_project_folder");
  expect(opens.map((f) => [f.machine?.nodeId, f.workspaceRoot])).toEqual([["cc-07", "/home/ubuntu/Developer/api"]]);
  expect((await received(page)).some((f) => f.type === "browse_directory" && f.machine?.nodeId === "cc-07")).toBe(true);
  expect(await localProjectFrames(page)).toEqual([]);
  // The Run on list shows the new project on cc-07.
  await page.locator("[data-new-thread-toolbar]").getByLabel("Run on").click();
  await expect(page.locator('[data-machine-row="cc-07"] [data-machine-projects]').first()).toHaveText("api");
});

test("the sidebar and the palette command add a new folder on the Run on machine", async ({ page }) => {
  await newThreadOn(page, "studio-node", "Mac Studio");
  const palette = page.getByTestId("command-palette");
  // The sidebar's project scope menu leads with Add project (v1 SidebarProjectScopeFilter).
  await page.getByRole("combobox", { name: "Filter threads by project" }).click();
  await page.getByRole("option", { name: "Add project" }).click();
  await expect(palette.getByText("Add project on Mac Studio")).toBeVisible();
  await page.keyboard.press("Escape");
  await page.keyboard.press("ControlOrMeta+KeyK");
  await palette.getByRole("combobox").fill("Add project");
  await palette.getByRole("option", { name: "Add project", exact: true }).click();
  await expect(palette.getByText("Add project on Mac Studio")).toBeVisible();
  await palette.getByRole("option", { name: /Local folder/ }).click();
  // A folder that does not exist there yet: Create & Add makes it on Mac Studio.
  await palette.getByRole("combobox").fill("~/Developer/new-thing/");
  await palette.getByRole("button", { name: /^Create & Add/ }).click();
  await expect(palette).not.toBeVisible();
  await expect(page.locator("[data-new-thread-toolbar]").getByLabel("Run on")).toHaveText("Mac Studio");
  await expect(page.locator("[data-new-thread-hero]").getByRole("heading")).toContainText("new-thing");
  const creates = (await received(page)).filter((f) => f.type === "create_project");
  expect(creates.map((f) => [f.machine?.nodeId, f.workspaceRoot, f.createWorkspaceRootIfMissing])).toEqual([["studio-node", "~/Developer/new-thing", true]]);
  expect(await localProjectFrames(page)).toEqual([]);
});

test("a machine on an older GOAT 2 says in place why it cannot add a project, and Run on stays on it", async ({ page }) => {
  await newThreadOn(page, "mini-node", "Mac mini");
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "Add project" }).click();
  const palette = page.getByTestId("command-palette");
  await expect(palette.getByRole("alert")).toContainText("Mac mini runs an older GOAT 2 that cannot add projects from another machine");
  await expect(palette.getByRole("option", { name: /Local folder/ })).toHaveCount(0);
  await settled(page);
  await page.screenshot({ path: SHOTS + "/remote-add-project-outdated.png" });
  await page.keyboard.press("Escape");
  await expect(page.locator("[data-new-thread-toolbar]").getByLabel("Run on")).toHaveText("Mac mini");
  expect(await localProjectFrames(page)).toEqual([]);
});

test("Add project on This machine still opens this machine's sources", async ({ page }) => {
  await openNewChat(page);
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "Add project" }).click();
  const palette = page.getByTestId("command-palette");
  await expect(palette.getByRole("option", { name: /Local folder/ })).toBeVisible();
  await expect(palette.getByRole("option", { name: /Git URL/ })).toBeVisible();
  await expect(palette.getByRole("alert")).toHaveCount(0);
});
