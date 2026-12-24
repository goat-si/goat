// Linux without Chromium's sandbox: the Security & System card in Light and Dark on the fake host, in each state. Screenshots
// go to the lane scratch folder.
import { expect, test } from "@playwright/test";
import { mkdirSync } from "node:fs";

const shots = `${process.env.HOME}/.cache/goat2/scratch/chromium-sandbox/shots`;
mkdirSync(shots, { recursive: true });

const COMMAND = "sudo chown root:root '/home/me/goat2-desktop/chrome-sandbox' && sudo chmod 4755 '/home/me/goat2-desktop/chrome-sandbox'";
const STATES = {
  "lost-in-update": { sandboxed: false, helper: "not_set_up", lostInUpdate: true, fixCommand: COMMAND },
  "not-set-up": { sandboxed: false, helper: "not_set_up", lostInUpdate: false, fixCommand: COMMAND },
  ready: { sandboxed: false, helper: "ready", lostInUpdate: false, fixCommand: null },
} as const;

for (const theme of ["light", "dark"] as const) {
  for (const [name, status] of Object.entries(STATES)) {
    test(`browser sandbox card ${name} ${theme}`, async ({ page }) => {
      await page.addInitScript((value) => {
        Object.defineProperty(window, "goat2Desktop", {
          configurable: true,
          value: { platform: "linux", getChromiumSandboxStatus: async () => value },
        });
      }, status);
      await page.setViewportSize({ width: 1280, height: 900 });
      await page.emulateMedia({ colorScheme: theme });
      await page.goto("/?fake=1");
      // The first page of a cold dev server compiles on request, and so does the first Settings page.
      await page.getByRole("button", { name: "Account and settings" }).click({ timeout: 30_000 });
      await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
      await page.locator("[data-settings-nav]").getByRole("button", { name: "Security & System", exact: true }).click({ timeout: 30_000 });
      const card = page.locator("[data-chromium-sandbox]");
      await expect(card).toContainText("The browser sandbox is off");
      await expect(card.locator("code")).toHaveCount(status.fixCommand === null ? 0 : 1);
      await page.screenshot({ path: `${shots}/settings-${name}-${theme}.png` });
      await page.setViewportSize({ width: 760, height: 900 });
      expect(await card.evaluate((node) => node.scrollWidth <= node.clientWidth)).toBe(true);
      await page.screenshot({ path: `${shots}/settings-${name}-${theme}-narrow.png` });
    });
  }
}
