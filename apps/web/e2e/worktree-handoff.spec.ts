import { expect, test, type Page } from "@playwright/test";
import { homedir } from "node:os";

// "Create worktree for this thread" lives in the thread details' workspace section, never as a bar above the composer;
// its result shows above the composer, as wide as the banners attached to it (owner report 2026-12-12).
const out = homedir() + "/.cache/goat2/scratch/worktree-handoff/";
const frames = (page: Page) => page.evaluate(() => (window as unknown as { __goat2FakeHost: { received: Array<{ type: string; threadId?: string; branch?: string }> } }).__goat2FakeHost.received);

for (const theme of ["light", "dark"] as const) {
  test(`creates a worktree from the thread details in ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
    await page.goto("/?fake=worktree-handoff");
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    const composerArea = page.locator("[data-chat-composer-area]");
    const details = page.locator('[data-thread-details-panel="inline"]');
    const row = details.getByRole("button", { name: "Create worktree for this thread" });
    await expect(row).toBeVisible();
    await expect(composerArea.getByText("Create worktree for this thread")).toHaveCount(0);
    await expect(row).toHaveAttribute("aria-expanded", "false");
    await page.screenshot({ path: out + `e2e-collapsed-${theme}.png`, animations: "disabled" });

    await row.click();
    await expect(row).toHaveAttribute("aria-expanded", "true");
    const branch = details.getByLabel("New branch");
    await expect(branch).toBeFocused();
    await branch.fill("feature/billing-webhooks");
    await page.screenshot({ path: out + `e2e-expanded-${theme}.png`, animations: "disabled" });
    await details.getByRole("button", { name: "Create worktree", exact: true }).click();

    expect(await frames(page)).toContainEqual(expect.objectContaining({ type: "handoff_worktree", threadId: "t-billing", branch: "feature/billing-webhooks" }));
    // The thread has its worktree now: the row leaves the details and the result shows above the composer.
    await expect(details.getByRole("button", { name: "Create worktree for this thread" })).toHaveCount(0);
    const result = composerArea.locator("[data-worktree-handoff-result]");
    await expect(result).toContainText("Worktree created.");
    await expect(result).toContainText("The setup script failed.");
    // As wide as a banner attached to the composer (app.css [data-composer-lane]): the same step in from both of the
    // composer's edges, and the corner of a card.
    const { banner, composer, inset, corner, card } = await composerArea.evaluate((area) => {
      const edges = (el: Element) => { const rect = el.getBoundingClientRect(); return { left: rect.left, right: rect.right }; };
      const result = area.querySelector("[data-worktree-handoff-result]")!;
      const probe = document.createElement("i");
      probe.style.cssText = "position:absolute;width:var(--composer-attached-inset);border-top-left-radius:var(--radius-card)";
      result.parentElement!.append(probe);
      const measured = getComputedStyle(probe);
      const values = {
        banner: edges(result), composer: edges(area.querySelector("[data-chat-composer-surface]")!),
        inset: parseFloat(measured.width), corner: getComputedStyle(result).borderTopLeftRadius, card: measured.borderTopLeftRadius,
      };
      probe.remove();
      return values;
    });
    expect(inset).toBeGreaterThan(0);
    expect(Math.abs(banner.left - composer.left - inset)).toBeLessThanOrEqual(2);
    expect(Math.abs(composer.right - banner.right - inset)).toBeLessThanOrEqual(2);
    expect(corner).toBe(card);
    await page.mouse.move(700, 500);
    await page.screenshot({ path: out + `e2e-created-${theme}.png`, animations: "disabled" });
    await result.getByRole("button", { name: "Dismiss" }).click();
    await expect(result).toHaveCount(0);
  });
}

test("a narrow window offers the row in the details popover, and Escape folds the form without closing it", async ({ page }) => {
  await page.setViewportSize({ width: 820, height: 800 });
  await page.goto("/?fake=worktree-handoff");
  await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();
  await expect(page.locator("[data-chat-composer-area]").getByText("Create worktree for this thread")).toHaveCount(0);
  await page.getByRole("button", { name: "Toggle thread details panel" }).click();
  const popover = page.locator('[data-thread-details-panel="popover"]');
  const row = popover.getByRole("button", { name: "Create worktree for this thread" });
  await row.click();
  await expect(popover.getByLabel("New branch")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(popover.getByLabel("New branch")).toHaveCount(0);
  await expect(row).toBeFocused();
  await expect(row).toHaveAttribute("aria-expanded", "false");
  await expect(popover).toBeVisible();
});
