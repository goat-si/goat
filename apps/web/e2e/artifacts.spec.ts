// GOAT Artifacts P1-D (docs/design/artifacts-p1d.md): the Artifacts surface end to end on the demo host's "artifacts"
// scene: rail -> list -> open -> version switch -> diff -> restore as a new version -> another machine's artifact ->
// save a live visual as an artifact, with no CSP violation anywhere and the frame refusing to be embedded elsewhere.
// The demo render route (vite.config.ts) sends the same frame headers as goat2-host's /api/artifacts/render route.
import { expect, test, type Page } from "@playwright/test";

const SHOTS = "e2e/.results/artifacts";

/** CSP violations that touch an artifact frame: reported inside one (its URL) or naming its URL. The chat view has an
 * unrelated "Framing ''" report from before this lane (scene v1-rich-blocks shows it too), so it is not counted here. */
function trackCsp(page: Page): string[] {
  const violations: string[] = [];
  page.on("console", (message) => {
    const text = message.text();
    const where = message.location().url;
    if (!/Content Security Policy|Refused to (frame|load|execute|apply)/i.test(text)) return;
    if (/artifact-render/.test(where) || /artifact-render/.test(text)) violations.push(text + " @ " + where);
  });
  return violations;
}

async function open(page: Page) {
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=artifacts");
}

test("rail, list, open, versions, diff, restore and another machine's artifact", async ({ page }) => {
  const violations = trackCsp(page);
  await open(page);
  const railItem = page.locator('[data-rail-dest="artifacts"] [role="button"], [data-rail-dest="artifacts"] button, [data-rail-dest="artifacts"] .artifact-rail-item').first();
  await expect(railItem).toBeVisible();
  await railItem.click();

  const sidebar = page.locator("[data-artifacts-sidebar]");
  await expect(sidebar).toContainText("Sidebar flicker report");
  await expect(sidebar).toContainText("Release checklist");
  await expect(sidebar).toContainText("Mac Studio");
  await expect(sidebar).toContainText("Fleet load dashboard");
  await expect(page.locator("[data-artifacts-well-empty]")).toBeVisible();

  await sidebar.getByRole("button", { name: /Sidebar flicker report/ }).click();
  const viewer = page.locator("[data-artifact-viewer]");
  await expect(viewer.locator("[data-artifact-title]")).toHaveText("Sidebar flicker report");
  const shown = viewer.locator('iframe[data-artifact-frame][data-shown="true"]');
  await expect(shown).toHaveAttribute("sandbox", "allow-scripts allow-forms");
  await expect(shown.contentFrame().locator("#t")).toHaveText("Sidebar flicker report v3");
  await page.waitForTimeout(300);
  await page.emulateMedia({ colorScheme: "light" });
  await page.screenshot({ path: SHOTS + "-open-light.png" });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.waitForTimeout(300);
  await page.screenshot({ path: SHOTS + "-open-dark.png" });
  await page.emulateMedia({ colorScheme: "light" });

  // Version switch: v2 loads in a hidden frame and replaces v3 once it has loaded.
  await viewer.locator("[data-artifact-version-picker]").selectOption("2");
  await expect(viewer.locator('iframe[data-artifact-frame][data-shown="true"][data-artifact-version="2"]').contentFrame().locator("#t")).toHaveText("Sidebar flicker report");
  await expect(viewer.locator("iframe[data-artifact-frame]")).toHaveCount(1);

  await viewer.locator('[data-artifact-tab="code"]').click();
  await expect(viewer.locator("[data-artifact-text]")).toContainText("Keyed by thread id");
  await viewer.locator('[data-artifact-tab="diff"]').click();
  await expect(viewer.locator("[data-artifact-diff-summary]")).toContainText("v1 → v2");
  await expect(viewer.locator('[data-artifact-diff] tr[data-diff="added"]').first()).toBeVisible();
  await page.screenshot({ path: SHOTS + "-diff-light.png" });

  // Restore v2 as v4: history stays, the new latest has v2's text.
  const restore = viewer.locator("[data-artifact-restore]");
  await expect(restore).toHaveText("Restore as v4");
  await restore.click();
  await expect(viewer.locator("[data-artifact-notice]")).toHaveText("Restored v2 as v4.");
  await expect(viewer.locator("[data-artifact-version-picker]")).toHaveValue("4");
  await expect(viewer.locator("[data-artifact-version-picker] option")).toHaveCount(4);
  await expect(viewer.locator("[data-artifact-restore]")).toHaveCount(0);
  await viewer.locator('[data-artifact-tab="preview"]').click();
  await expect(viewer.locator('iframe[data-artifact-frame][data-shown="true"]').contentFrame().locator("#t")).toHaveText("Sidebar flicker report");
  await expect(sidebar.locator("[data-artifact-row]").filter({ hasText: "Sidebar flicker report" })).toContainText("v4");

  // Another machine's artifact opens through the connected host.
  await sidebar.getByRole("button", { name: /Fleet load dashboard/ }).click();
  await expect(viewer.locator("[data-artifact-machine]")).toHaveText("Mac Studio");
  await expect(viewer.locator('iframe[data-artifact-frame][data-shown="true"]').contentFrame().locator("#t")).toHaveText("Fleet load dashboard");

  // A non-frame kind draws with the chat renderer.
  await sidebar.getByRole("button", { name: /Release checklist/ }).click();
  await expect(viewer.locator("[data-artifact-text]")).toContainText("Announce");
  await page.emulateMedia({ colorScheme: "dark" });
  await page.waitForTimeout(300);
  await page.screenshot({ path: SHOTS + "-markdown-dark.png" });

  expect(violations).toEqual([]);
});

test("a live visual is saved as an artifact in one click and opens in Artifacts", async ({ page }) => {
  const violations = trackCsp(page);
  await open(page);
  const visual = page.locator('[data-timeline] [data-live-visual="true"]').first();
  await visual.scrollIntoViewIfNeeded();
  await visual.hover();
  const save = visual.locator("[data-save-artifact]");
  await expect(save).toHaveAttribute("data-save-artifact", "idle");
  await save.click();
  await expect(save).toHaveAttribute("data-save-artifact", "saved");
  await page.screenshot({ path: SHOTS + "-saved-light.png" });
  await page.getByRole("button", { name: "Open in Artifacts" }).click();
  const viewer = page.locator("[data-artifact-viewer]");
  await expect(viewer.locator("[data-artifact-title]")).toHaveText(/./);
  await expect(viewer.locator('iframe[data-artifact-frame][data-shown="true"]').contentFrame().locator(".card h3")).toHaveText("Sidebar rows");
  await expect(page.locator("[data-artifacts-sidebar] [data-artifact-project='api-server']")).toContainText("Sidebar flicker report");
  expect(violations).toEqual([]);
});

test("the frame refuses to be embedded by any page but its own shell", async ({ page, baseURL }) => {
  await open(page);
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.locator("[data-artifacts-sidebar]").getByRole("button", { name: /Sidebar flicker report/ }).click();
  const frame = page.locator('iframe[data-artifact-frame][data-shown="true"]');
  await expect(frame.contentFrame().locator("#t")).toHaveText("Sidebar flicker report v3");
  const src = new URL((await frame.getAttribute("src")) ?? "", baseURL).toString();

  const evil = await page.context().newPage();
  await evil.route("https://evil.example/**", (route) => route.fulfill({
    contentType: "text/html",
    body: '<!doctype html><iframe id="f" src="' + src.replace(/"/g, "&quot;") + '"></iframe>',
  }));
  await evil.goto("https://evil.example/");
  // Blocked by frame-ancestors: Chromium swaps the frame for its error page, so the artifact never runs there.
  await expect.poll(() => evil.frames().find((f) => f !== evil.mainFrame())?.url() ?? "", { timeout: 10_000 }).toMatch(/^chrome-error:/);
  await expect(evil.frameLocator("#f").locator("#t")).toHaveCount(0);
  await evil.close();
});

test("a project's Artifacts (N) row in the thread sidebar opens an artifact in the right panel", async ({ page }) => {
  const violations = trackCsp(page);
  await open(page);
  await page.locator("[data-sidebar-organize-trigger]").click();
  await page.locator('[data-organize-section="group-by"]').click();
  await page.locator('[data-organize-group="project"]').click();
  await page.keyboard.press("Escape");
  const row = page.locator("[data-project-artifacts]").filter({ hasText: "Artifacts (2)" }).first();
  await expect(row).toBeVisible();
  await row.locator("[data-project-artifacts-toggle]").click();
  await row.getByRole("button", { name: /Sidebar flicker report/ }).click();
  const panel = page.locator('[data-right-panel="artifact"]');
  await expect(panel.locator("[data-artifact-title]")).toHaveText("Sidebar flicker report");
  await expect(panel.locator('iframe[data-artifact-frame][data-shown="true"]').contentFrame().locator("#t")).toHaveText("Sidebar flicker report v3");
  await page.waitForTimeout(300);
  await page.screenshot({ path: SHOTS + "-panel-light.png" });
  expect(violations).toEqual([]);
});
