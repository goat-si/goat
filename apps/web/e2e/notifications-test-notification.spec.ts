// Settings › Notifications › Send test notification against the fake host, in Light and Dark. Window.Notification is
// a stub that records what the page shows (the real OS banner is outside the page), so the spec checks the one banner
// the button asks for and the status line the person reads after it.
import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const out = join(import.meta.dirname, "out");
mkdirSync(out, { recursive: true });

async function openNotificationSettings(page: Page, scheme: "light" | "dark") {
  await page.addInitScript(() => {
    const w = window as unknown as { __shown: Array<{ title: string; body?: string }>; Notification: unknown };
    w.__shown = [];
    class StubNotification extends EventTarget {
      static permission = "granted";
      static requestPermission = async () => "granted";
      constructor(title: string, options?: { body?: string }) {
        super();
        w.__shown.push({ title, body: options?.body });
      }
      close() {}
    }
    w.Notification = StubNotification;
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
  test("Send test notification shows one banner and says where to look (" + scheme + ")", async ({ page }) => {
    await openNotificationSettings(page, scheme);
    const row = page.locator("#test-notification");
    await row.scrollIntoViewIfNeeded();
    await row.getByRole("button", { name: "Send test notification" }).click();
    await expect(row).toContainText("Test notification sent. If nothing appeared");
    await expect
      .poll(() => page.evaluate(() => (window as unknown as { __shown: unknown[] }).__shown))
      .toEqual([{ title: "GOAT test notification", body: "Alerts from GOAT will look like this." }]);
    await page.screenshot({ path: join(out, "notifications-test-notification-" + scheme + ".png") });
  });
}
