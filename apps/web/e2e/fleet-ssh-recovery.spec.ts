import { expect, test } from "@playwright/test";
import { mkdir } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";

for (const theme of ["light", "dark"] as const) {
  test(`offline SSH recovery in ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 1600, height: 900 });
    await page.emulateMedia({ colorScheme: theme });
    await page.goto("/?fake=1");
    await page.waitForFunction(() => Boolean((window as unknown as { __goat2FakeHost?: unknown }).__goat2FakeHost));
    await page.evaluate(() => (window as unknown as { __goat2FakeHost: { showFleetSnapshot(s: unknown): void } }).__goat2FakeHost.showFleetSnapshot({ machines: [
      { status: { machine: { nodeId: "demo-local", name: "This device" }, state: "online" } },
      { status: { machine: { nodeId: "peer-a", name: "Peer A" }, state: "offline", lastSeenAt: "2026-12-01T12:00:00Z" } },
    ] }));
    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    await page.locator("[data-settings-nav]").getByRole("button", { name: "Fleet", exact: true }).click();
    await page.locator('[data-fleet-host-menu-trigger="peer-a"]').click();
    const action = page.locator('[data-fleet-action="ssh-recovery"]');
    await expect(action).toBeVisible();
    const directory = join(homedir(), ".cache", "goat2", "scratch", "pr077");
    await mkdir(directory, { recursive: true });
    await page.screenshot({ path: join(directory, `${theme}-row.png`) });
    await action.click();
    const dialog = page.getByRole("dialog");
    await expect(dialog).toContainText("goat2-host service status");
    await expect(dialog).toContainText("goat2-host service restart");
    await page.screenshot({ path: join(directory, `${theme}-dialog.png`) });
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
  });
}
