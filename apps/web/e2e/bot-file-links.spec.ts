// Owner bug 2026-12-11: in Bot Chat a bot's links to a folder and files outside its workspace did nothing. A click now
// opens the bot thread's right panel: the folder as a Files listing, a Markdown file in the WYSIWYG preview, a file
// with no preview as an honest card. Back returns to the bot's overview, and a right click offers the file actions.
import { expect, test, type Page } from "@playwright/test";

const FOLDER = "/Users/jun/Documents/GEHI084";

async function shot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  await page.screenshot({ path: dir ? dir + "/" + name + ".png" : test.info().outputPath(name + ".png") });
}

for (const scheme of ["light", "dark"] as const) {
  test("a bot's folder and file links open the right panel, and Back returns to the overview (" + scheme + ")", async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/?fake=bot-file-links");
    const folderLink = page.locator('[data-markdown-file-link="' + FOLDER + '"]');
    await expect(folderLink).toBeVisible();
    await shot(page, "bot-file-links-chat-" + scheme);

    // The folder opens as a listing of its own files in the thread's panel, where the overview was.
    await folderLink.click();
    const files = page.locator("[data-files-surface]");
    await expect(files).toBeVisible();
    await expect(files.getByRole("treeitem", { name: "INDEX.md" })).toBeVisible();
    await expect(files.getByRole("treeitem", { name: "notes" })).toBeVisible();
    const back = page.getByRole("button", { name: "Back to Overview" });
    await expect(back).toBeVisible();
    await expect(page.locator("[data-right-panel-tabbar]").getByRole("button", { name: "Back to Overview" })).toBeVisible();
    await shot(page, "bot-file-links-folder-" + scheme);

    // A Markdown link opens the rendered document.
    await page.locator('[data-markdown-file-link="' + FOLDER + '/INDEX.md"]').click();
    await expect(files.getByRole("heading", { name: "GEHI084 강의 노트" })).toBeVisible();
    await shot(page, "bot-file-links-markdown-" + scheme);

    // A file with no preview says so, with a way to save it.
    await page.locator('[data-markdown-file-link="' + FOLDER + '/1강~14강 필기.hwp"]').click();
    await expect(files.getByText("No preview for this file")).toBeVisible();
    await expect(files.locator("[data-files-viewer] [data-surface-subheader]")).toHaveCount(1);
    await expect(files.getByRole("button", { name: "Save file" })).toBeVisible();
    await shot(page, "bot-file-links-binary-" + scheme);

    // Back returns to the bot's overview; the next link opens the panel again.
    await back.click();
    await expect(files).toHaveCount(0);
    await expect(back).toHaveCount(0);
    await folderLink.click();
    await expect(page.locator("[data-files-surface]")).toBeVisible();

    // A right click offers the file actions this window can run (a browser window has no Finder to reveal in).
    await folderLink.click({ button: "right" });
    const menu = page.locator("[data-markdown-file-action]");
    await expect(menu.first()).toBeVisible();
    await expect(menu).toHaveText(["Open in sidebar", "Open in editor", "Copy full path"]);
    await shot(page, "bot-file-links-menu-" + scheme);
    await page.keyboard.press("Escape");
  });
}
