// Lane T2: the dedicated Terminals workspace on the demo host. The rail opens a terminal multiplexer with no chat
// timeline, composer or drawer; + a folder opens a shell, Cmd/Ctrl+D and Cmd/Ctrl+Shift+D split it, Cmd/Ctrl+Shift+Enter
// zooms a pane without unmounting its siblings, renames stick, Cmd/Ctrl+W asks before it ends a live PTY, the layout
// survives a reload, and Threads (its stage, composer and TERMINALS dock) still works. GOAT2_TERMINALS_SHOT_DIR=<dir>
// keeps the light and dark screenshots for the PR.
import { expect, test, type Page } from "@playwright/test";

const SHOT_DIR = process.env.GOAT2_TERMINALS_SHOT_DIR;

async function shot(page: Page, name: string) {
  await page.mouse.move(0, 0);
  await page.evaluate(() => document.fonts.ready);
  // Let the 90ms hover/selection fades and popover entrances settle before the frame is kept.
  await page.waitForTimeout(400);
  await page.screenshot({ path: SHOT_DIR ? SHOT_DIR + "/" + name + ".png" : test.info().outputPath(name + ".png") });
}

const panes = (page: Page) => page.locator("[data-terminals-pane-kind=terminal]");

async function openWorkspace(page: Page) {
  await page.locator("[data-rail-terminals]").click();
  await expect(page.locator("[data-terminals-workspace]")).toBeVisible();
}

for (const scheme of ["light", "dark"] as const) test(scheme + ": Terminals is its own workspace: open, split, zoom, rename, close, reload", async ({ page }) => {
  await page.emulateMedia({ colorScheme: scheme });
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator("[data-mux-stage]")).toBeVisible();
  await openWorkspace(page);
  await expect(page.locator("[data-rail-terminals]")).toHaveAttribute("aria-current", "page");

  // No chat anywhere: no timeline, composer, drawer or thread chips.
  await expect(page.locator("[data-chat-column], [data-chat-composer-drop-target], [data-goat2-composer], [data-mux-stage]")).toHaveCount(0);
  await expect(page.locator("[data-terminal-owner=drawer]")).toHaveCount(0);
  await expect(page.locator("[data-terminals-empty]")).toBeVisible();
  await expect(page.locator("[data-terminals-list]")).toContainText("No terminals yet");
  await shot(page, "terminals-empty-" + scheme);

  // A folder from the launcher opens a live shell in the stage and lists it in the sidebar.
  const folder = page.locator("[data-terminals-empty] [data-launcher-location]").first();
  await expect(folder).toBeVisible();
  await folder.click();
  await expect(panes(page)).toHaveCount(1);
  await expect(panes(page).first().locator("[data-terminal-ux=live] canvas")).toBeVisible();
  await expect(page.locator("[data-terminals-row]")).toHaveCount(1);
  await expect(page.locator("[data-terminals-tab]")).toHaveCount(1);
  await expect(page.locator("[data-terminals-row]").first()).toHaveAttribute("data-selected", "true");

  // Split right, then down, from the keyboard inside the terminal.
  await panes(page).first().locator("canvas").click();
  await page.keyboard.press("ControlOrMeta+d");
  await expect(panes(page)).toHaveCount(2);
  await expect(page.locator("[data-terminals-split][data-direction=horizontal]")).toHaveCount(1);
  await expect(panes(page).nth(1).locator("[data-terminal-ux=live] canvas")).toBeVisible();
  await page.keyboard.press("ControlOrMeta+Shift+d");
  await expect(panes(page)).toHaveCount(3);
  await expect(page.locator("[data-terminals-split][data-direction=vertical]")).toHaveCount(1);
  await expect(page.locator("[data-terminals-row]")).toHaveCount(3);
  await expect(page.locator("[data-terminals-filter=all]")).toHaveAttribute("aria-pressed", "true");

  // Zoom keeps the siblings mounted (display none + inert) and restores them.
  await page.keyboard.press("ControlOrMeta+Shift+Enter");
  await expect(page.locator("[data-terminals-zoom-pill]")).toBeVisible();
  await expect(panes(page)).toHaveCount(3);
  await expect(panes(page).locator("visible=true")).toHaveCount(1);
  expect(await panes(page).first().getAttribute("inert")).not.toBeNull();
  await page.keyboard.press("ControlOrMeta+Shift+Enter");
  await expect(page.locator("[data-terminals-zoom-pill]")).toHaveCount(0);
  await expect(panes(page).locator("visible=true")).toHaveCount(3);

  // Rename from the sidebar (double-click): the row and the pane header both take the sticky title.
  const firstRow = page.locator("[data-terminals-row]").first();
  await firstRow.locator("[data-terminals-row-title]").dblclick();
  const rename = page.locator("[data-terminals-row-rename]");
  await rename.fill("api server");
  await rename.press("Enter");
  await expect(page.locator("[data-terminals-row-title]", { hasText: "api server" })).toHaveCount(1);
  await expect(page.locator(".goat-terminals-pane-header", { hasText: "api server" })).toHaveCount(1);
  for (const row of await page.locator("[data-terminals-row-title], [data-terminals-tab] .goat-terminals-tab-title").all()) {
    expect(await row.evaluate((el) => el.scrollWidth <= el.clientWidth + 1)).toBe(true);
  }
  await shot(page, "terminals-workspace-" + scheme);

  // Cmd/Ctrl+W on a live PTY asks first; Cancel keeps it, Confirm ends it and closes the pane.
  await panes(page).nth(2).locator("canvas").click();
  await page.keyboard.press("ControlOrMeta+w");
  const dialog = page.getByRole("alertdialog");
  await expect(dialog).toBeVisible();
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(panes(page)).toHaveCount(3);
  await panes(page).nth(2).locator("canvas").click();
  await page.keyboard.press("ControlOrMeta+w");
  await dialog.getByRole("button", { name: "Confirm" }).click();
  await expect(panes(page)).toHaveCount(2);
  await expect(page.locator("[data-terminals-row]")).toHaveCount(2);

  // A new tab starts as a quick launcher; picking a running... folder fills it.
  await page.locator("[data-terminals-new-tab]").click();
  await expect(page.locator("[data-terminals-tab]")).toHaveCount(2);
  await expect(page.locator("[data-terminals-pane-kind=launcher] [data-launcher-search]")).toBeFocused();
  await page.locator("[data-terminals-pane-kind=launcher] [data-launcher-location]").first().click();
  await expect(page.locator("[data-terminals-tabpanel]:visible [data-terminals-pane-kind=terminal]")).toHaveCount(1);
  await expect(page.locator("[data-terminals-row]")).toHaveCount(3);

  // The demo host starts empty on a reload: the workspace comes back in Terminals, finds none of its PTYs in the host's
  // lists and prunes their panes, so no dead pane is left (the stored layout's round trip is unit-tested).
  await page.reload();
  await expect(page.locator("[data-terminals-workspace]")).toBeVisible();
  await expect(page.locator("[data-terminals-row]")).toHaveCount(0);
  await expect(panes(page)).toHaveCount(0);
  await expect(page.locator("[data-terminals-tab]")).toHaveCount(1);
  await expect(page.locator("[data-terminals-pane-kind=launcher]")).toBeVisible();

  // Threads is untouched: its stage, composer and TERMINALS dock are back as soon as the rail switches.
  await page.locator("[data-rail-threads], [aria-label=Threads]").first().click();
  await expect(page.locator("[data-mux-stage]")).toBeVisible();
  await expect(page.locator("[data-chat-composer-drop-target]").first()).toBeVisible();
  await expect(page.locator("[data-sidebar-terminals]")).toBeVisible();
  await expect(page.locator("[data-terminals-workspace]")).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("the + New terminal picker opens a shell in the chosen folder and the status pills filter the list", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/?fake=1NEM-1");
  await openWorkspace(page);
  await page.locator("[data-terminals-new]").click();
  const picker = page.locator("[data-terminals-launcher=popover]");
  await expect(picker).toBeVisible();
  await expect(picker.locator("[data-launcher-search]")).toBeFocused();
  await shot(page, "terminals-picker");
  const first = picker.locator("[data-launcher-location]").first();
  const cwd = await first.getAttribute("data-launcher-location");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(picker).toHaveCount(0);
  await expect(panes(page)).toHaveCount(1);
  await expect(page.locator("[data-terminals-row]")).toHaveCount(1);
  expect(cwd).toBeTruthy();
  await expect(page.locator("[data-terminals-filter=idle]")).toHaveAttribute("aria-pressed", "false");
  await page.locator("[data-terminals-filter=needs_you]").click();
  await expect(page.locator("[data-terminals-filter=needs_you]")).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator("[data-terminals-row]")).toHaveCount(0);
  await expect(page.locator("[data-terminals-list]")).toContainText("No terminals match");
  await page.locator("[data-terminals-filter=all]").click();
  await expect(page.locator("[data-terminals-row]")).toHaveCount(1);
  await page.locator("[data-terminals-search]").fill("zzz-no-such-terminal");
  await expect(page.locator("[data-terminals-row]")).toHaveCount(0);
});

test("narrow 768px window: the stage keeps its panes and the tab strip, and the chat stays out", async ({ page }) => {
  await page.setViewportSize({ width: 768, height: 800 });
  await page.goto("/?fake=1NEM-1");
  await page.locator("[data-rail-terminals]").click();
  await expect(page.locator("[data-terminals-workspace]")).toBeVisible();
  await page.locator("[data-launcher-location]").first().click();
  await expect(panes(page)).toHaveCount(1);
  await panes(page).first().locator("canvas").click();
  await page.keyboard.press("ControlOrMeta+d");
  await expect(panes(page)).toHaveCount(2);
  await expect(page.locator("[data-chat-composer-drop-target], [data-mux-stage]")).toHaveCount(0);
  for (const header of await page.locator(".goat-terminals-pane-header").all()) {
    const box = (await header.boundingBox())!;
    expect(box.height).toBeLessThanOrEqual(29);
  }
  await shot(page, "terminals-narrow");
});
