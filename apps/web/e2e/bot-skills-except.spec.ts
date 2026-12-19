import { expect, test } from "@playwright/test";
import { mkdirSync } from "node:fs";

// B-14: Settings > Bots & Channels > a bot > Tools keeps out named skills ("All but these") on a host that serves
// skill except lists. UX_SHOT_DIR captures the card in light and dark.
for (const scheme of ["light", "dark"] as const) {
  test(`bot skills can be all but some (${scheme})`, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.goto("/?fake=1");
    await expect(page.locator("[data-frame], [data-new-bot]").first()).toBeVisible();
    await page.evaluate(() => (window as unknown as { __goat2Fake: { serveBotTools(): void } }).__goat2Fake.serveBotTools());
    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    await page.locator("[data-settings-nav]").getByRole("button", { name: "Bots & Channels", exact: true }).click();
    await page.locator("[data-bot-row]").first().click();
    const tools = page.locator('[data-bot-card="tools"]');
    await expect(tools).toBeVisible();
    await tools.getByRole("switch", { name: "Allow all skills" }).click();
    const modes = tools.getByRole("radiogroup", { name: "Which skills" });
    await modes.getByRole("radio", { name: "All but these" }).click();
    await expect(modes.getByRole("radio", { name: "All but these" })).toHaveAttribute("aria-checked", "true");
    await tools.getByRole("textbox", { name: "Skills to leave out" }).fill("deploy\nbilling");
    await expect(tools.getByRole("button", { name: "Save" })).toBeEnabled();
    await tools.scrollIntoViewIfNeeded();
    const dir = process.env.UX_SHOT_DIR;
    if (dir) {
      mkdirSync(dir, { recursive: true });
      await tools.screenshot({ path: `${dir}/bot-tools-skills-except-${scheme}.png` });
    }
    await tools.getByRole("button", { name: "Save" }).click();
    await expect.poll(() => page.evaluate(() => (window as unknown as { __goat2Fake: { received: Array<{ type: string; tools?: unknown }> } })
      .__goat2Fake.received.filter((f) => f.type === "update_bot" && f.tools !== undefined).at(-1)?.tools)).toEqual({ mcpServers: "all", skills: { except: ["deploy", "billing"] } });
  });
}
