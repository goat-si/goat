// Owner report 2026-12-24: an artifact made in one thread and named in another thread or a bot chat could not be opened
// there. A goat-artifact link opens it in the right panel of a thread, a bot chat and beside a side chat, and in a new tab
// from a popped-out thread, which has no panel. Scene "artifact-links" (src/host/demoArtifactLinks.ts).
import { expect, test, type Page } from "@playwright/test";

const LINK = "[data-markdown-artifact-link]";
const PANEL = "[data-right-panel=artifact]";

async function shot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  await page.mouse.move(700, 120);
  await page.waitForTimeout(300);
  await page.screenshot({ path: dir ? dir + "/" + name + ".png" : test.info().outputPath(name + ".png") });
}

async function open(page: Page, scheme: "light" | "dark", path = "/?fake=artifact-links") {
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(path);
}

async function openThread(page: Page) {
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
}

for (const scheme of ["light", "dark"] as const) {
  test("a thread opens an artifact another thread made (" + scheme + ")", async ({ page }) => {
    await open(page, scheme);
    await openThread(page);
    const links = page.locator('[data-timeline="t-copy"] ' + LINK);
    await expect(links).toHaveCount(3);
    await expect(links.first()).toHaveText("Sidebar flicker reportHTML page");
    await expect(links.nth(1)).toHaveText("Sidebar flicker reportHTML page · v1");
    // A machine this app has not heard from: the link's own words, and nothing is asked of it.
    await expect(links.nth(2)).toHaveText("Trace viewer");
    await shot(page, "artifact-link-thread-" + scheme);
    await links.first().click();
    await expect(page.locator(PANEL)).toBeVisible();
    await expect(page.frameLocator(PANEL + " iframe").getByRole("heading").first()).toBeVisible();
    await shot(page, "artifact-link-thread-open-" + scheme);
  });

  test("a bot chat opens it in place of the bot's overview (" + scheme + ")", async ({ page }) => {
    await open(page, scheme);
    const link = page.locator("[data-bot-chat-column] " + LINK).first();
    await expect(link).toHaveText("Sidebar flicker reportHTML page");
    await shot(page, "artifact-link-bot-" + scheme);
    await link.click();
    await expect(page.locator(PANEL)).toBeVisible();
    await expect(page.getByRole("button", { name: "Back to Overview" })).toBeVisible();
    await expect(page.frameLocator(PANEL + " iframe").getByRole("heading").first()).toBeVisible();
    await shot(page, "artifact-link-bot-open-" + scheme);
  });

  test("a popped-out thread opens it in a new tab (" + scheme + ")", async ({ page, context }) => {
    await open(page, scheme, "/popout/thread/t-copy?fake=artifact-links");
    const link = page.locator(LINK).first();
    await expect(link).toHaveText("Sidebar flicker reportHTML page");
    const [tab] = await Promise.all([context.waitForEvent("page"), link.click()]);
    await tab.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    expect(new URL(tab.url()).searchParams.get("surface")).toBe("artifact");
    await expect(tab).toHaveTitle("Sidebar flicker report");
    const frame = tab.locator(PANEL + " iframe");
    await expect(frame).toHaveAttribute("sandbox", /allow-scripts/);
    await expect(frame).not.toHaveAttribute("sandbox", /allow-same-origin/);
    await expect(tab.frameLocator(PANEL + " iframe").getByRole("heading").first()).toBeVisible();
    await shot(tab, "artifact-link-new-tab-" + scheme);
    // No app around this page: the actions that lead to a thread or the Artifacts page are not offered.
    await tab.locator("[data-right-panel=artifact] .artifact-actions-menu > summary").click();
    await expect(tab.locator("[data-artifact-delete]")).toBeVisible();
    await expect(tab.locator("[data-artifact-source-thread], [data-artifact-revise], [data-artifact-open-studio]")).toHaveCount(0);
  });
}

test("a side chat opens it beside itself, at the version the link names", async ({ page }) => {
  await open(page, "light");
  await openThread(page);
  await page.keyboard.press("ControlOrMeta+Slash");
  await page.locator("[data-side-chat-surface] " + LINK).first().click();
  await expect(page.locator(PANEL)).toBeVisible();
  await expect(page.getByRole("tablist", { name: "Panel tabs" }).getByRole("tab")).toHaveCount(2);
  await page.locator('[data-timeline="t-copy"] ' + LINK).nth(1).click();
  await expect(page.locator(PANEL)).toContainText("v1");
});
