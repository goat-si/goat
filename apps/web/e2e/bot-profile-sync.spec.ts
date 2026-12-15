import { expect, test } from "@playwright/test";
import type { BotProfile, ThreadCard } from "@goat2/contracts-rs";

type DemoWindow = {
  __goat2FakeHost: {
    cardSubs: Set<string>;
    world: { bots: BotProfile[]; threads: Record<string, { card: ThreadCard }> };
    emit(frame: unknown): void;
  };
};

for (const scheme of ["light", "dark"] as const) {
  test(`a profile-only change updates sidebar and open chat in place (${scheme})`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.emulateMedia({ colorScheme: scheme });
    const path = "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png";
    await page.route("**" + path + "*", (route) => route.fulfill({
      contentType: "image/png", path: "../../assets/goat2/goat2-180.png",
    }));
    await page.goto("/?fake=2R-1");
    const selected = page.locator("[data-bot-sidebar] [data-selected=true][role=button]").first();
    await expect(selected).toBeVisible();
    const botId = await selected.getAttribute("data-tile") ?? await selected.getAttribute("data-bot-row");
    await expect(page.locator(".bh-inspector-hero-name")).toBeVisible();
    await expect(page.locator("[data-bot-chat-column]")).toBeVisible();
    await page.evaluate(() => document.fonts.ready.then(() => true));
    const shots = process.env.UX_SHOT_DIR;
    if (shots) await page.screenshot({ path: `${shots}/before-${scheme}.png` });
    await page.evaluate(({ botId, path }) => {
      const fake = (window as unknown as DemoWindow).__goat2FakeHost;
      const profile = fake.world.bots.find((b) => b.botId === botId);
      if (!profile) throw new Error("No selected profile");
      const bot = { ...profile, name: "Build review", purpose: "Review builds",
        face: { ...profile.face, imageUrl: path, imageCrop: "square" } };
      for (const subId of fake.cardSubs) fake.emit({ type: "bot_changed", subId, bot });
    }, { botId, path });
    await expect(selected).toContainText("Build review");
    await expect(page.locator(".bh-inspector-hero-name")).toHaveText("Build review");
    const photo = selected.locator("img");
    await expect(photo).toHaveAttribute("src", new RegExp(path));
    await expect.poll(() => photo.evaluate((img: HTMLImageElement) => img.naturalWidth)).toBeGreaterThan(0);
    const title = page.getByText("Build review", { exact: true }).filter({ visible: true }).first();
    await expect(title.locator("..").locator("img")).toHaveAttribute("src", new RegExp(path));
    await expect(page.locator("[data-inspector-face-btn] img")).toHaveAttribute("src", new RegExp(path));
    if (shots) await page.screenshot({ path: `${shots}/after-${scheme}.png` });
    await page.evaluate((botId) => {
      const fake = (window as unknown as DemoWindow).__goat2FakeHost;
      const bot = fake.world.bots.find((b) => b.botId === botId);
      for (const subId of fake.cardSubs) fake.emit({ type: "bot_changed", subId, bot });
    }, botId);
    await expect(photo).toHaveCount(0);
    await expect(selected).not.toContainText("Build review");
  });
}

test("a title-only card change updates the mounted Threads sidebar", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  const row = page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]');
  await expect(row).toBeVisible();
  await page.evaluate(() => {
    const fake = (window as unknown as DemoWindow).__goat2FakeHost;
    const card = { ...fake.world.threads["t-copy"]!.card, title: "Updated build notes", cardSeq: 5000 };
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
  });
  await expect(row).toContainText("Updated build notes");
});
