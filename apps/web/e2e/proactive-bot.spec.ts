import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";

async function saveShot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  if (!dir) return;
  mkdirSync(dir, { recursive: true });
  await page.screenshot({ path: `${dir}/${name}.png` });
}

for (const scheme of ["dark", "light"] as const) {
  test(`proactive bot briefing card, confirmed draft modal, and settings (${scheme})`, async ({ page }) => {
    await page.setViewportSize({ width: 1360, height: 860 });
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.goto("/?fake=proactive");
    await expect
      .poll(() => page.evaluate(() => document.documentElement.classList.contains("dark")))
      .toBe(scheme === "dark");

    // Select the main GOAT bot in Pinned bots (proactive briefings belong to the main bot).
    await page
      .getByRole("list", { name: "Pinned bots" })
      .getByRole("button", { name: "GOAT", exact: true })
      .click();

    // 1. Populated Proactive Briefing Card above the composer in BotChat.
    const card = page.locator("[data-proactive-briefing-card]").first();
    await expect(card).toBeVisible();
    await expect(card.locator("[data-proactive-unread-dot]")).toBeVisible();
    await expect(card.locator('[data-proactive-source="github"]')).toBeVisible();
    await expect(card.locator('[data-proactive-source="threads"]')).toBeVisible();
    await expect(card.locator('[data-proactive-source="slack"]')).toBeVisible();

    // Expand provenance drawer ("Why this fired").
    await card.locator("[data-proactive-why-toggle]").click();
    await expect(card.locator("[data-proactive-provenance]")).toBeVisible();

    await saveShot(page, `web-proactive-briefing-${scheme}`);

    // 2. Open human-confirmed Draft Reply modal for passive Slack highlight.
    await card.locator("[data-proactive-draft-reply]").first().click();
    const modal = page.locator("[data-proactive-draft-modal]");
    await expect(modal).toBeVisible();
    await expect(modal.locator("[data-proactive-draft-safety]")).toBeVisible();
    await expect(modal.locator("[data-proactive-draft-send]")).toBeEnabled();

    await saveShot(page, `web-proactive-draft-modal-${scheme}`);

    // Confirm sending edited reply and verify modal closes cleanly.
    await modal.locator("[data-proactive-draft-textarea]").fill("Yes, v2.4 migration check passed on staging.");
    await modal.locator("[data-proactive-draft-send]").click();
    await expect(modal).toHaveCount(0);

    // 3. Navigate to Settings -> Bots & Channels -> GOAT (main bot) -> Proactive Bot card.
    const channelsShortcut = page.getByRole("button", { name: /Open Channels settings/i }).first();
    await expect(channelsShortcut).toBeVisible();
    await channelsShortcut.click();

    await page
      .getByRole("region", { name: "Bots" })
      .getByRole("button", { name: /^GOAT\b/ })
      .first()
      .click();

    const proactiveCard = page.locator('[data-bot-card="proactive"]');
    await expect(proactiveCard).toBeVisible();
    await proactiveCard.scrollIntoViewIfNeeded();

    const tokenInput = proactiveCard.locator("[data-proactive-discord-token-input]");
    await expect(tokenInput).toHaveAttribute("type", "password");

    await saveShot(page, `web-proactive-settings-${scheme}`);
  });
}
