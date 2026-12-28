// #7555: Threads per section, picked in the organize popover, limits an open top section and survives a reload. What
// "Show more" reveals lasts through a search and ends with a reload.
import { expect, test, type Page } from "@playwright/test";

const stored = JSON.stringify({ hideInProjects: true, sections: [
  { id: "rel", title: "Release", collapsed: false,
    members: ["t-usage-limit", "t-attachments", "t-copy", "t-cron", "t-inv", "t-csv", "t-auth", "t-mem", "t-billing"] },
] });
const members = (page: Page) => page.locator("[data-top-member]").evaluateAll(rows => rows.map(row => row.getAttribute("data-top-member")));
const shot = (page: Page, name: string, width = 340) =>
  page.screenshot({ path: test.info().outputPath(name + ".png"), clip: { x: 0, y: 0, width, height: 760 } });

test.use({ deviceScaleFactor: 2 });

for (const scheme of ["light", "dark"] as const) {
  test(scheme + ": five of nine threads, the other four on request, and all of them again", async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/?fake=sidebar-sections");
    await page.evaluate(value => localStorage.setItem("goat2:sidebar:top-sections:v1", value), stored);
    await page.reload();
    // The first page of a run waits for Vite to compile the app.
    await page.locator("[data-sidebar-row]").first().waitFor({ timeout: 40_000 });

    const trigger = page.locator("[data-sidebar-organize-trigger]").first();
    const limit = page.getByRole("combobox", { name: "Threads per section" });
    await trigger.click();
    await page.locator('[data-organize-section="group-by"]').click();
    await page.locator('[data-organize-group="project"]').click();
    await page.locator('[data-organize-section="group-by"]').click();
    await expect(page.locator("[data-top-member]")).toHaveCount(9);
    const all = await members(page);
    await page.locator('[data-organize-section="advanced"]').click();
    await expect(limit).toHaveText("Show all");
    await limit.click();
    await expect(page.getByRole("option")).toHaveCount(16);
    await shot(page, "setting-options-" + scheme, 640);
    await page.getByRole("option", { name: "5", exact: true }).click();
    await expect(limit).toHaveText("5");
    await expect.poll(() => members(page)).toEqual(all.slice(0, 5));
    await page.mouse.move(1200, 850);
    await shot(page, "setting-" + scheme, 640);
    await page.keyboard.press("Escape");
    await expect(limit).toBeHidden();

    const more = page.locator("[data-top-show-more]");
    await expect(more).toHaveText("Show 4 more");
    await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
    await expect(page.locator('[data-slot="tooltip-popup"]')).toHaveCount(0);
    await shot(page, "section-limited-" + scheme);
    await more.click();
    await expect(more).toHaveText("Show less");
    expect(await members(page)).toEqual(all);
    await page.mouse.move(1200, 850);
    await shot(page, "section-all-" + scheme);

    const search = page.getByRole("combobox", { name: "Search threads" });
    await search.fill("cron");
    await expect(page.locator("[data-top-section]")).toHaveCount(0);
    await search.fill("");
    await expect(more).toHaveText("Show less");

    await page.reload();
    await expect(more).toHaveText("Show 4 more", { timeout: 40_000 });
    expect(await members(page)).toEqual(all.slice(0, 5));
  });
}
