import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";

async function saveShot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  if (!dir) return;
  mkdirSync(dir, { recursive: true });
  // Controls fade over a few frames when they become disabled; a picture shows where they end up.
  await page.screenshot({ animations: "disabled", path: `${dir}/${name}.png` });
}

async function openProactiveChat(page: Page, scheme: "dark" | "light") {
  await page.setViewportSize({ width: 1360, height: 960 });
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
  await page.goto("/?fake=proactive");
  await expect.poll(() => page.evaluate(() => document.documentElement.classList.contains("dark"))).toBe(scheme === "dark");
  // Proactive briefings belong to the main bot.
  await page.getByRole("list", { name: "Pinned bots" }).getByRole("button", { name: /^GOAT\b/ }).click();
}

for (const scheme of ["dark", "light"] as const) {
  test(`proactive briefing card, draft modal and conversational message (${scheme})`, async ({ page }) => {
    await openProactiveChat(page, scheme);

    // The sidebar and rail mark the main bot while a briefing is unread or a draft waits.
    await expect(page.locator("[data-bot-sidebar] [data-proactive-attention-dot]")).toBeVisible();
    await expect(page.getByRole("button", { name: /^GOAT, .*New proactive update/ }).first()).toBeVisible();

    // The structured card: reasons on every item, three items, then Show 1 more.
    const card = page.locator("[data-proactive-briefing-card]");
    await expect(card).toBeVisible();
    await expect(card.locator("[data-proactive-item]")).toHaveCount(3);
    await expect(card.locator("[data-proactive-why-surfaced]").first()).toContainText("CI status changed");
    await expect(card.locator("[data-proactive-why-surfaced]")).toHaveCount(3);
    await expect(card.getByRole("group", { name: "Proactive update controls" })).toBeVisible();
    // The conversation and the inspector's section are up before the first picture.
    await expect(page.getByText("Want me to look into the failing check?")).toBeVisible();
    await expect(page.locator('[data-inspector-section="proactive"]')).toBeVisible();
    await saveShot(page, `web-proactive-card-collapsed-${scheme}`);

    const showMore = card.getByRole("button", { name: "Show 1 more" });
    await showMore.click();
    await expect(card.locator("[data-proactive-item]")).toHaveCount(4);
    await card.locator("[data-proactive-item]").last().scrollIntoViewIfNeeded();
    await saveShot(page, `web-proactive-card-expanded-${scheme}`);
    await card.getByRole("button", { name: "Show less" }).click();

    // Human-confirmed draft reply.
    await card.locator("[data-proactive-draft-reply]").first().click();
    const modal = page.locator("[data-proactive-draft-modal]");
    await expect(modal.locator("[data-proactive-draft-safety]")).toBeVisible();
    await expect(modal.locator("[data-proactive-draft-send]")).toBeEnabled();
    await saveShot(page, `web-proactive-draft-modal-${scheme}`);
    await modal.locator("[data-proactive-draft-textarea]").fill("Yes, the v2.4 migration check passed on staging.");
    await modal.locator("[data-proactive-draft-send]").click();
    await expect(modal).toHaveCount(0);

    // The conversational messages: ordinary bot bubbles with links, each with its quiet controls.
    await card.locator("[data-proactive-dismiss]").click();
    await expect(card).toHaveCount(0);
    const prLink = page.locator('[data-timeline-row-kind="message"] a[href="https://github.com/goat-si/goat/pull/4812"]');
    await expect(prLink).toBeVisible();
    await expect(page.locator('a[href="https://github.com/goat-si/goat/actions/runs/9021"]')).toBeVisible();
    const footers = page.locator('[data-bot-slot="proactive"]');
    await expect(footers).toHaveCount(2);
    await expect(footers.last()).toHaveText("Pause 4h·Turn off·Settings");
    // With the briefing dismissed and the draft sent, the inspector is one line.
    const compact = page.locator("[data-proactive-inspector-compact]");
    await expect(compact).toContainText("Proactive · ");
    await expect.poll(async () => (await compact.boundingBox())?.height ?? 0).toBeLessThan(40);
    await expect(compact.getByRole("button", { name: "Pause 4h" })).toBeVisible();
    await expect(compact.getByRole("button", { name: "Proactive settings" })).toBeVisible();
    await saveShot(page, `web-proactive-chat-${scheme}`);

    // Quote and reply work on a proactive message like on any answer.
    const lastRow = page.locator('[data-timeline-row-kind="message"][data-message-role="assistant"]').last();
    await lastRow.hover();
    await lastRow.locator("[data-bot-reply]").click();
    await expect(page.locator("[data-bot-reply-chip]")).toContainText("Hold off on testing");

    // Turn off, then Undo from the toast.
    const turnOff = footers.last().getByRole("button", { name: "Turn off" });
    await turnOff.click();
    await expect(page.getByText("Proactive updates turned off")).toBeVisible();
    await expect(turnOff).toBeDisabled();
    // Every footer follows the saved setting, not only the one that was clicked.
    for (const footer of await footers.all()) {
      await expect(footer.getByRole("button", { name: "Turn off" })).toBeDisabled();
      await expect(footer.getByRole("button", { name: "Pause 4h" })).toBeDisabled();
    }
    await saveShot(page, `web-proactive-turned-off-${scheme}`);
    await page.getByRole("button", { name: "Undo" }).click();
    await expect(turnOff).toBeEnabled();
  });

  test(`proactive settings on and off, reached from a message (${scheme})`, async ({ page }) => {
    await openProactiveChat(page, scheme);
    await page.locator('[data-bot-slot="proactive"]').last().getByRole("button", { name: "Settings" }).click();

    const settings = page.locator('[data-bot-card="proactive"]');
    // The link itself brings the card to the top of the page.
    await expect(settings.getByRole("heading", { name: "Proactive activity and briefings" })).toBeInViewport();
    await expect(settings.locator("[data-proactive-status-header]")).toHaveAttribute("data-proactive-status-header", "active");
    await expect(settings.locator("[data-proactive-next-briefing]")).toBeVisible();
    await expect(settings.locator("[data-proactive-token-usage]")).toContainText("of 50,000");
    await expect(settings.locator("[data-proactive-discord-token-input]")).toHaveAttribute("type", "password");
    await saveShot(page, `web-proactive-settings-on-${scheme}`);

    const master = settings.getByRole("switch", { name: "Enable proactive briefings" });
    await master.click();
    await expect(master).toHaveAttribute("aria-checked", "false");
    await expect(settings.locator("[data-proactive-status-header]")).toHaveAttribute("data-proactive-status-header", "off");
    await expect(settings.locator('[data-proactive-level="balanced"]')).toBeDisabled();
    await expect(settings.locator("[data-proactive-time-input]")).toBeDisabled();
    await expect(settings.getByRole("button", { name: "Run briefing now" })).toBeDisabled();
    await settings.evaluate((el) => el.scrollIntoView({ block: "start" }));
    await saveShot(page, `web-proactive-settings-off-${scheme}`);

    await settings.getByRole("button", { name: "Quiet hours in Notifications" }).click();
    await expect(page.locator("#quiet-hours")).toBeInViewport();
  });
}
