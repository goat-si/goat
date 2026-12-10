// GOAT View Multiplexer (Part 7 P1-26, MUX-2) on the demo host: a sidebar thread dragged over the open thread's
// composer highlights the composer only (Composer-First Drop Precedence), dragged to the stage's right edge it previews
// a split, and dropped there it makes a Space listed under SPACES. Cmd/Ctrl+Shift+Enter zooms a pane without unmounting
// its sibling. GOAT2_MUX_SHOT_DIR=<dir> keeps the screenshots for the PR.
import { expect, test, type Page } from "@playwright/test";

const SHOT_DIR = process.env.GOAT2_MUX_SHOT_DIR;

async function shot(page: Page, name: string) {
  await page.screenshot({ path: SHOT_DIR ? SHOT_DIR + "/" + name + ".png" : test.info().outputPath(name + ".png") });
}

for (const scheme of ["light", "dark"] as const) test(scheme + ": drag a thread to make a Space, composer first, zoom keeps panes mounted", async ({ page }) => {
  await page.emulateMedia({ colorScheme: scheme });
  const consoleErrors: string[] = [];
  page.on("console", (message) => { if (message.type() === "error") consoleErrors.push(message.text()); });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  const stage = page.locator("[data-mux-stage]");
  await expect(stage).toBeVisible();
  await expect(page.locator("[data-sidebar-quick-terminal]")).toBeVisible();
  await expect(page.locator("[data-sidebar-spaces]")).toHaveCount(0);
  const row = page.locator('[data-sidebar-row="goat2-local:t-auth"][data-testid=sidebar-row-card]');
  await expect(row).toBeVisible();
  const rowBox = (await row.boundingBox())!;
  const stageBox = (await stage.boundingBox())!;

  await page.mouse.move(rowBox.x + 60, rowBox.y + rowBox.height / 2);
  await page.mouse.down();
  await page.mouse.move(rowBox.x + 90, rowBox.y + rowBox.height / 2 + 12, { steps: 4 });

  const composer = stage.locator("[data-chat-composer-drop-target]").first();
  const composerBox = (await composer.boundingBox())!;
  await page.mouse.move(composerBox.x + composerBox.width / 2, composerBox.y + composerBox.height / 2, { steps: 12 });
  await expect(stage).toHaveAttribute("data-drag-over-composer", "single");
  expect(await stage.getAttribute("data-pending-split")).toBeNull();
  await expect(page.locator("[data-mux-drop-preview]")).toHaveCount(0);
  if (scheme === "light") await shot(page, "mux-composer-first");

  await page.mouse.move(stageBox.x + stageBox.width - 30, stageBox.y + stageBox.height * 0.3, { steps: 12 });
  await expect(stage).toHaveAttribute("data-pending-split", "single:right");
  expect(await stage.getAttribute("data-drag-over-composer")).toBeNull();
  await expect(page.locator("[data-mux-drop-preview]")).toBeVisible();
  if (scheme === "light") await shot(page, "mux-split-preview");
  await page.mouse.up();

  const panes = page.locator("[data-mux-pane-id]");
  await expect(panes).toHaveCount(2);
  await expect(page.locator("[data-sidebar-spaces] [data-space-row]")).toHaveCount(1);
  await page.waitForTimeout(700);
  await shot(page, "mux-space-" + scheme);

  const first = panes.nth(0);
  const second = panes.nth(1);
  await first.locator(".goat-mux-pane-title").click();
  await page.keyboard.press("Control+Shift+Enter");
  await expect(page.locator("[data-mux-zoom-pill]")).toBeVisible();
  await expect(second).toBeHidden();
  expect(await second.getAttribute("inert")).not.toBeNull();
  if (scheme === "light") await shot(page, "mux-zoomed");
  await page.keyboard.press("Control+Shift+Enter");
  await expect(second).toBeVisible();
  await expect(panes).toHaveCount(2);
  expect(consoleErrors.filter((text) => /NaN|invalid value/i.test(text))).toEqual([]);
});

test("the quick terminal opens one PTY in a pane, the drawer never draws or adds one, and detaching keeps it", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  const stage = page.locator("[data-mux-stage]");
  await expect(stage).toBeVisible();
  const terminalsBar = page.locator("[data-sidebar-terminals] .goat-mux-terminals-bar");
  await expect(terminalsBar).toHaveText("Terminals (0)");
  await page.locator("[data-sidebar-quick-terminal]").click();
  const terminalPane = page.locator("[data-mux-pane-kind=terminal]");
  await expect(terminalPane.locator("canvas")).toHaveCount(1);
  await expect(page.locator("[data-mux-pane-id]")).toHaveCount(2);
  await expect(terminalsBar).toHaveText("Terminals (1)");
  // React's dev StrictMode subscribes, unsubscribes and subscribes the pane's hold: the drawer stays closed and empty.
  await page.waitForTimeout(1000);
  await expect(terminalsBar).toHaveText("Terminals (1)");
  await expect(page.locator("[data-terminal-drawer-toggle]")).toHaveAttribute("aria-pressed", "false");
  await expect(page.locator("[data-terminal-owner=drawer] canvas")).toHaveCount(0);

  await terminalPane.locator("[data-mux-pane-close]").click();
  await expect(page.locator("[data-mux-pane-id]")).toHaveCount(0);
  await expect(terminalsBar).toHaveText("Terminals (1)");
  if (await terminalsBar.getAttribute("aria-expanded") === "false") await terminalsBar.click();
  const row = page.locator("[data-terminal-row]");
  await expect(row).toBeVisible();
  const label = row.locator(".goat-mux-row-label");
  expect(await label.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  if (SHOT_DIR) await page.screenshot({ path: SHOT_DIR + "/mux-terminal-row.png" });
});

