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
  await page.screenshot({ path: join(out, "fleet-m7.png") });
});

test("Fleet Analysis tab shows this device's telemetry (Paper M7a-W)", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1");
  await page.getByTitle("Fleet").click();
  await page.getByRole("tab", { name: "Analysis" }).click();
  const analysis = page.locator("[data-fleet-analysis]");
  await expect(analysis.getByRole("heading", { name: "Fleet" })).toBeVisible();
  await expect(analysis.getByRole("status")).toHaveText("2 running");
  await expect(analysis).toContainText("HOTTEST");
  await expect(analysis).toContainText("HOSTS 1/1");
  // Need-you counts come with R-C3: a dash until then.
  await expect(analysis.getByRole("region", { name: "Threads" })).toContainText("NEED YOU—");
  const host = analysis.locator("[data-fleet-host]");
  await expect(host).toHaveCount(1);
  await expect(host).toContainText("This device");
  await expect(host).toContainText("23%"); // CPU
  await expect(host).toContainText("56%"); // memory
  await expect(host).toContainText("0.3"); // load per core
  await page.screenshot({ path: join(out, "fleet-m7a.png") });
  // The tab is remembered: leaving Fleet and coming back opens Analysis again.
  await page.getByTitle("Threads", { exact: true }).first().click();
  await page.getByTitle("Fleet").click();
  await expect(page.locator("[data-fleet-analysis]")).toBeVisible();
  // Table brings the table back.
  await page.getByRole("tab", { name: "Table" }).click();
  await expect(page.locator("[data-fleet-screen]").getByRole("table")).toBeVisible();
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
  // The last-known running count is dimmed like the bars (slice D1).
  await expect(page.locator("[data-fleet-running]")).toHaveCSS("opacity", "0.55");
});

test("Settings › Machines (Paper M1): a Fleet row's Settings… opens this machine's page", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1");
  await page.getByTitle("Fleet").click();
  await page.locator("[data-fleet-screen]").getByRole("button", { name: "Settings…" }).click();
  const settings = page.locator('[data-settings-page="machines"]');
  await expect(settings.getByRole("heading", { name: "This device" })).toBeVisible();
  await expect(settings.getByRole("status")).toHaveText("Online · This Mac · GOAT 0.0.0+demo");
  await expect(settings).toContainText("Running2");
  // Need-you counts come with R-C3: unknown is a dash, never a measured 0.
  await expect(settings).toContainText("Waiting on you—");
  await expect(settings).toContainText("Memory free7 GBof 16 GB");
  await expect(settings).toContainText("Load31%per core");
  // Controls other lanes own are drawn, disabled, tagged Planned, with the tooltip naming what comes.
  for (const id of ["machines-run-agents", "machines-connect", "machines-phone-notifications", "machines-pairing", "machines-details", "machines-add"]) {
    await expect(page.locator(`[data-planned-tag="${id}"]`)).toBeVisible();
  }
  await expect(settings.getByRole("switch").first()).toHaveAttribute("aria-disabled", "true");
  await expect(settings.getByRole("switch")).toHaveCount(3);
  await expect(settings.getByRole("button", { name: /Pair and revoke devices/ }).first()).toBeDisabled();
  await expect(settings.getByRole("button", { name: /Add a machine over SSH/ })).toBeDisabled();
  await expect(settings.getByRole("button", { name: /Port, routes, webhooks/ })).toBeDisabled();
  // No sample paired devices from the board: only the line that pairing comes later.
  await expect(settings).toContainText("Pairing phones and computers comes with a later GOAT 2 update.");
  await expect(settings).not.toContainText("iPhone");
  await page.screenshot({ path: join(out, "settings-machines-m1.png") });
});
