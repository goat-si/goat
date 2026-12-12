// Issue 5664 evidence: in a fresh setup with no provider on (fake scene 2LEV-2), a new thread's Send keeps the draft and
// asks for a model; the model picker then says a provider is needed and offers Add a provider instead of an empty
// Favorites list (a fresh main bot's Send opens the same picker: src/bot-home/BotWelcomeModel.test.tsx). Captures go to
// the test output folder and, when GOAT2_EVIDENCE_DIR is set, to that folder for the PR.
import { expect, test } from "@playwright/test";
import { copyFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";

for (const theme of ["light", "dark"] as const) {
  test(`Send with no provider explains that one is needed (${theme})`, async ({ page }, testInfo) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.emulateMedia({ colorScheme: theme });
    await page.goto("/?fake=2LEV-2");
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    const composer = page.locator('[data-goat2-composer] [role="textbox"]').first();
    await composer.click();
    await page.keyboard.type("hello");
    await page.keyboard.press("Enter");
    await expect(page.getByRole("alert").filter({ hasText: "Choose a model before starting." })).toBeVisible();
    await page.locator("[data-model-chip-trigger]").first().click();

    const panel = page.locator("[data-model-panel] [data-no-providers]");
    await expect(panel).toContainText("Add a provider to start");
    await expect(panel).toContainText("GOAT needs an AI provider, such as Claude Code or Codex, to run your message. Your message stays here.");
    await expect(panel.getByRole("button", { name: "Add a provider" })).toBeVisible();
    await expect(page.locator("[data-model-panel]")).not.toContainText("Star a model to keep it here.");
    await expect(composer).toHaveText("hello");

    const shot = testInfo.outputPath(`issue5664-no-provider-picker-${theme}.png`);
    await page.screenshot({ path: shot });
    const evidence = process.env.GOAT2_EVIDENCE_DIR;
    if (evidence) {
      mkdirSync(evidence, { recursive: true });
      copyFileSync(shot, join(evidence, `issue5664-no-provider-picker-${theme}.png`));
    }

    await panel.getByRole("button", { name: "Add a provider" }).click();
    await expect(page.locator("[data-model-panel]")).toHaveCount(0);
    await expect(page.getByText("Settings › Providers")).toBeVisible();
  });
}
