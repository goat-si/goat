// New folder (owner 2026-12-12): the Files tree and Add project's folder browser make a folder in place, on this machine
// or on the machine Add project targets, through the demo host's create frames. Evidence shots go to GOAT2_SHOTS_DIR.
import { expect, test, type Page } from "@playwright/test";

const SHOTS = process.env.GOAT2_SHOTS_DIR ?? "e2e/.results/shots";
type Frame = { type?: string; machine?: { nodeId?: string }; relativePath?: string; parentPath?: string; name?: string };
const received = (page: Page) =>
  page.evaluate(() => (window as unknown as { __goat2Fake: { received: Frame[] } }).__goat2Fake.received);

/** The palette fades in: screenshots wait for its opacity to settle (evidence only). */
async function settled(page: Page) {
  const palette = page.getByTestId("command-palette");
  await expect.poll(() => palette.evaluate((el) => { let o = 1; for (let n: Element | null = el; n; n = n.parentElement) o *= Number(getComputedStyle(n).opacity); return o; })).toBe(1);
}

for (const scheme of ["light", "dark"] as const) {
  test("the Files tree makes a nested folder from its header and selects it (" + scheme + ")", async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/?fake=1NEM-1");
    await page.locator("[data-right-panel-toggle]").first().click();
    await page.getByRole("button", { name: /^Files F$/i }).click();
    const tree = page.locator("[data-files-tree]");
    await expect(tree.getByRole("treeitem", { name: "src" })).toBeVisible();
    const button = tree.getByRole("button", { name: "New folder" });
    await expect(button).toBeVisible();
    await page.screenshot({ path: SHOTS + "/files-tree-" + scheme + ".png" });
    await button.click();
    const field = tree.locator("[data-new-folder-field] input");
    await expect(field).toBeFocused();
    await field.fill("notes/drafts");
    await page.screenshot({ path: SHOTS + "/files-new-folder-field-" + scheme + ".png" });
    await field.press("Enter");
    await expect(field).toHaveCount(0);
    await expect(tree.getByRole("treeitem", { name: /notes/ })).toBeVisible();
    const creates = (await received(page)).filter((f) => f.type === "workspace_create_directory");
    expect(creates.map((f) => f.relativePath)).toEqual(["notes/drafts"]);
    await page.screenshot({ path: SHOTS + "/files-new-folder-made-" + scheme + ".png" });
    // The header's New folder follows the selection: now the folder just made. Esc leaves without a request.
    await button.click();
    await expect(tree.locator("[data-new-folder-field] label")).toHaveText("New folder in notes/drafts");
    await page.keyboard.press("Escape");
    await expect(field).toHaveCount(0);
    expect((await received(page)).filter((f) => f.type === "workspace_create_directory")).toHaveLength(1);
  });

  test("Add project on another machine makes a new folder there and browses into it (" + scheme + ")", async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto("/?fake=machine-picker");
    await page.waitForFunction(() => Boolean((window as unknown as { __goat2Fake?: unknown }).__goat2Fake));
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await expect(page.locator("[data-thread-sidebar-header]")).toBeVisible({ timeout: 30_000 });
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" }).click();
    await page.locator("[data-new-thread-toolbar]").getByLabel("Run on").click();
    await page.locator('[data-machine-row="cc-07"]').click();
    await page.locator("[data-draft-project-trigger]").click();
    await page.getByRole("option", { name: "Add project" }).click();
    const palette = page.getByTestId("command-palette");
    await palette.getByRole("option", { name: /Local folder/ }).click();
    const input = palette.getByRole("combobox");
    await input.fill("~/Developer/new-app");
    const newFolder = palette.getByRole("option", { name: /New folder “new-app”/ });
    await expect(newFolder).toBeVisible();
    await settled(page);
    await page.screenshot({ path: SHOTS + "/palette-new-folder-" + scheme + ".png" });
    await newFolder.click();
    await expect(input).toHaveValue("~/Developer/new-app/");
    const creates = (await received(page)).filter((f) => f.type === "create_directory");
    expect(creates.map((f) => [f.machine?.nodeId, f.parentPath, f.name])).toEqual([["cc-07", "/home/ubuntu/Developer", "new-app"]]);
    await settled(page);
    await page.screenshot({ path: SHOTS + "/palette-new-folder-made-" + scheme + ".png" });
  });
}
