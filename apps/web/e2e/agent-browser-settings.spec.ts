// Track 6A-2 evidence: Settings > Computer use > Agent browser (agent access switch and blocked browser hosts) in
// Light and Dark on the fake host, with a host added through the editor. Screenshots go to the lane scratch folder.
import { expect, test } from "@playwright/test";
import { mkdirSync } from "node:fs";

const shots = `${process.env.HOME}/.cache/goat2/scratch/6a2_agent_browser`;
mkdirSync(shots, { recursive: true });

for (const theme of ["light", "dark"] as const) {
  test(`6A-2 Settings > Computer use > Agent browser ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.emulateMedia({ colorScheme: theme });
    await page.goto("/?fake=1");
    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    await page.locator("[data-settings-nav]").getByRole("button", { name: "Computer use", exact: true }).click();
    const card = page.locator("[data-agent-browser-card]");
    await card.scrollIntoViewIfNeeded();
    await expect(card.getByRole("switch", { name: "Let agents use the browser" })).toBeVisible();
    const input = card.getByRole("textbox", { name: "Host to block" });
    await input.fill("https://bank.example.com/login");
    await card.getByRole("button", { name: "Add" }).click();
    await expect(card.getByRole("alert")).toBeVisible();
    await input.fill("Bank.Example.COM");
    await card.getByRole("button", { name: "Add" }).click();
    await expect(card.getByText("bank.example.com", { exact: true })).toBeVisible();
    await input.fill("10.0.0.5");
    await card.getByRole("button", { name: "Add" }).click();
    await expect(card.getByText("10.0.0.5", { exact: true })).toBeVisible();
    await card.scrollIntoViewIfNeeded();
    await card.screenshot({ path: `${shots}/agent-browser-card-${theme}.png` });
    await page.screenshot({ path: `${shots}/settings-computer-use-${theme}.png` });
  });
}
