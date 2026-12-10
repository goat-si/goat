// N-3: Settings › Notifications › System notifications in the desktop app, against the fake host. The desktop bridge
// is a stub answering what the OS allows (apps/desktop/src/notifications/desktopNotificationStatus.ts gives the real
// answer); the row shows that answer and opens the OS settings, in Light and Dark.
import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const out = join(import.meta.dirname, "out");
mkdirSync(out, { recursive: true });

async function openNotificationSettings(page: Page, scheme: "light" | "dark") {
  await page.addInitScript(() => {
    const w = window as unknown as { goat2Desktop: unknown; __opened: number };
    w.__opened = 0;
    w.goat2Desktop = {
      platform: "win32",
      revealWindow: async () => {},
      setNotificationBadge: async () => {},
      getNotificationStatus: async () => ({ state: "denied", reason: "app-off", canOpenSettings: true }),
      openNotificationSettings: async () => {
        w.__opened += 1;
        return true;
      },
    };
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.emulateMedia({ colorScheme: scheme });
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator('[data-sidebar-row="goat2-local:t-billing"]')).toBeVisible();
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitemradio", { name: scheme === "dark" ? "Dark" : "Light" }).click();
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await page.getByRole("tab", { name: "Notifications", exact: true }).click();
  await expect(page.locator('[data-settings-page="notifications"]')).toBeVisible();
}

for (const scheme of ["light", "dark"] as const) {
  test("System notifications shows the OS answer and opens the OS settings (" + scheme + ")", async ({ page }) => {
    await openNotificationSettings(page, scheme);
    const row = page.locator('[data-os-notification-state="denied"]');
    await expect(row).toContainText("Off");
    await expect(page.getByText("Notifications from GOAT are turned off in your system settings.")).toBeVisible();
    await page.screenshot({ path: join(out, "notifications-os-status-" + scheme + ".png") });
    await row.getByRole("button", { name: "Open notification settings" }).click();
    await expect.poll(() => page.evaluate(() => (window as unknown as { __opened: number }).__opened)).toBe(1);
  });
}
