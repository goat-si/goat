// R-E: Fleet (Paper M7) against the fake host: the rail's Machines button opens Fleet, the graph and the Machines table
// show this device's sample, and the shot sits beside the board for the side-by-side check (docs/PAPER.md).
import { expect, test } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const out = join(import.meta.dirname, "out");
mkdirSync(out, { recursive: true });

test("Fleet Table tab shows this device from the host's fleet feed", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1");
  await page.getByTitle("Fleet").click();
  const screen = page.locator("[data-fleet-screen]");
  await expect(screen.getByRole("heading", { name: "Fleet" })).toBeVisible();
  await expect(screen.getByRole("status").first()).toHaveText("1 online · 2 running");
  const table = screen.getByRole("table");
  await expect(table.getByRole("row")).toHaveCount(2);
  const row = table.getByRole("row").nth(1);
  await expect(row).toContainText("This device");
  await expect(row.locator("[data-fleet-running]")).toHaveText("2");
  await expect(row).toContainText("31%"); // load 0.31 per core
  await expect(row).toContainText("56%"); // 9 of 16 GiB
  await expect(row).toContainText("59%"); // 582 of 994 GiB used
  await expect(page.locator("[data-fleet-sidebar]")).toContainText("This Mac · 2 running");
  // Analysis is not served yet: the tab is visible and disabled.
  await expect(screen.getByRole("tab", { name: "Analysis" })).toBeDisabled();
  await page.screenshot({ path: join(out, "fleet-m7.png") });
});

test("a refusal after a snapshot shows its reason and the machine as last known", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1");
  await page.getByTitle("Fleet").click();
  const screen = page.locator("[data-fleet-screen]");
  await expect(screen.getByRole("status").first()).toHaveText("1 online · 2 running");
  // The fake host turns the feed off as goat2-host does when the device id becomes unusable.
  await page.evaluate(() => {
    const host = (window as unknown as { __goat2FakeHost?: { refuseFleet(reason: string): void } }).__goat2FakeHost;
    if (!host) throw new Error("fake host handle missing");
    host.refuseFleet("this machine's device id cannot be read");
  });
  await expect(screen.getByRole("status").first()).toHaveText("Last known · this machine's device id cannot be read");
  // The connection is open: the machines say last known, not reconnecting.
  await expect(page.locator("[data-fleet-sidebar]")).toContainText("This Mac · Last known");
  await expect(page.locator("[data-fleet-screen]")).not.toContainText("Reconnecting");
});
