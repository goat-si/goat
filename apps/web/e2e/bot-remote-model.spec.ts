// Owner report 2026-12-16: on a secondary desktop, the synced main bot that answers on another machine (the Auto-Hub)
// showed its model picker greyed out and read-only. The picker now lists that machine's own models and changes the bot
// there: update_bot names the machine, the host forwards it (host_status.remoteBots).
import { expect, test, type Page } from "@playwright/test";
import type { ClientFrame } from "../src/host/wire.ts";

const HUB = "peer-studio";

async function shot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  await page.screenshot({ path: dir ? dir + "/" + name + ".png" : test.info().outputPath(name + ".png") });
}

for (const scheme of ["light", "dark"] as const) {
  test("the Hub's bot model is changed from another machine (" + scheme + ")", async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/?fake=bot-file-links-remote");
    await page.waitForFunction(() => "__goat2Fake" in window);
    await page.evaluate(() => {
      const w = window as unknown as { __goat2Fake: { send(frame: ClientFrame): void }; __updates: ClientFrame[] };
      w.__updates = [];
      const send = w.__goat2Fake.send.bind(w.__goat2Fake);
      w.__goat2Fake.send = (frame) => {
        if (frame.type === "update_bot") w.__updates.push(frame);
        send(frame);
      };
    });
    const chip = page.locator("[data-bot-chat-column] [data-goat2-composer] button[data-model-chip-trigger]");
    await expect(chip).toBeEnabled();
    await chip.click();
    const popup = page.locator("[data-model-chip-popup]");
    await expect(popup).toBeVisible();
    await popup.locator('button[data-rail-provider="codex"]').click();
    const terra = popup.locator("button[data-model-row]").filter({ hasText: "GPT-6.1 Terra" });
    await expect(terra).toBeVisible();
    await shot(page, "bot-remote-model-picker-" + scheme);
    await terra.click();
    await expect.poll(() => page.evaluate(() => (window as unknown as { __updates: ClientFrame[] }).__updates.length)).toBe(1);
    const update = await page.evaluate(() => (window as unknown as { __updates: ClientFrame[] }).__updates[0]);
    expect(update).toMatchObject({ type: "update_bot", machine: { nodeId: HUB }, defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-terra" } });
    await expect(chip).toContainText("Terra");
    await shot(page, "bot-remote-model-changed-" + scheme);
  });
}
