// Devin sweep 2026-12-07 (UX lane): on Windows GOAT 2 said "This Mac" for the local machine and showed Mac
// shortcuts ("Usage (⌘U)"). The machine label and the Cmd/Ctrl shortcut labels follow the platform; macOS keeps
// "This Mac" and ⌘. The platform is set the way the desktop app reports it (navigator.platform).
import { expect, test, type Page } from "@playwright/test";

const platforms = [
  { platform: "Win32", machine: "This PC", usage: "Usage (Ctrl+U)", sidebar: "Toggle main sidebar (Ctrl+B)", wrong: "This Mac" },
  { platform: "MacIntel", machine: "This Mac", usage: "Usage (⌘U)", sidebar: "Toggle main sidebar (⌘B)", wrong: "This PC" },
  { platform: "Linux x86_64", machine: "This computer", usage: "Usage (Ctrl+U)", sidebar: "Toggle main sidebar (Ctrl+B)", wrong: "This Mac" },
];

async function asPlatform(page: Page, platform: string) {
  await page.addInitScript((value) => Object.defineProperty(Navigator.prototype, "platform", { get: () => value }), platform);
  await page.setViewportSize({ width: 1440, height: 900 });
}

for (const p of platforms) {
  test(`${p.platform}: the local machine and shortcuts read the way this platform says them`, async ({ page }) => {
    await asPlatform(page, p.platform);
    await page.goto("/?fake=2R-1");
    // Rail: Usage's tooltip names its shortcut.
    await page.locator('[data-rail-hover-target][aria-label="Usage"]').first().hover();
    await expect(page.getByText(p.usage, { exact: true })).toBeVisible();
    // Threads: the sidebar toggle's tooltip.
    await page.goto("/?fake=1NEM-1");
    await page.getByRole("button", { name: "Toggle main sidebar" }).first().hover();
    await expect(page.getByText(p.sidebar, { exact: true })).toBeVisible();
    // New thread: where it runs.
    await page.getByRole("button", { name: /New chat/ }).first().click();
    await expect(page.getByLabel(/^Run context: /).first()).toHaveAccessibleName(new RegExp(`^Run context: ${p.machine}`));
    await expect(page.locator("body")).not.toContainText(p.wrong);
  });
}

// Catalog strings that name the machine follow it too, in every language (coordinator copy decision 2026-12-07):
// a provider's detail page has a row for this machine, "This PC" / "이 PC" on Windows, "This Mac" / "이 Mac" on macOS.
const detailRows = [
  { platform: "Win32", en: "This PC", ko: "이 PC" },
  { platform: "MacIntel", en: "This Mac", ko: "이 Mac" },
  { platform: "Linux x86_64", en: "This computer", ko: "이 컴퓨터" },
];
for (const p of detailRows) {
  test(`${p.platform}: a provider's row for this machine names it in English and Korean`, async ({ page }) => {
    await asPlatform(page, p.platform);
    await page.goto("/?fake=1PBB-2");
    await expect(page.getByText(p.en, { exact: true }).first()).toBeVisible();
    await page.evaluate(() => { document.documentElement.lang = "ko"; });
    await expect(page.getByText(p.ko, { exact: true }).first()).toBeVisible();
  });
}
