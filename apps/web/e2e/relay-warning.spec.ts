import { expect, test } from "@playwright/test";

test("Fleet and Machines show the host relay thresholds at equality", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1");
  await page.getByRole("button", { name: "Fleet" }).click();
  await expect(page.locator("[data-fleet-screen]")).toBeVisible();
  await page.evaluate(() => {
    const host = (window as unknown as { __goat2FakeHost: { showFleetSnapshot(snapshot: unknown): void } }).__goat2FakeHost;
    host.showFleetSnapshot({
      machines: [
        { status: { machine: { nodeId: "local", name: "Local" }, state: "online", version: "1" } },
        { status: { machine: { nodeId: "peer", name: "Away peer" }, state: "offline", version: "1" } },
        { status: { machine: { nodeId: "peer2", name: "Other peer" }, state: "offline", version: "1" } },
      ],
      relay: { bytesToday: 30_000_000_000, capBytes: 30_000_000_000, deviceWarningBytes: 5_000_000_000, perMachineBytes: { peer: 5_000_000_000, peer2: 25_000_000_000 } },
    });
  });
  await expect(page.locator("[data-fleet-relay-warning]")).toContainText("30 GB");
  await expect(page.locator('[data-fleet-device-relay-warning="peer"]')).toHaveAttribute("aria-label", /5 GB/);
  if (process.env.RELAY_PROOF_DIR) await page.screenshot({ path: `${process.env.RELAY_PROOF_DIR}/fleet.png` });
  await page.locator('[data-fleet-machine-row="peer"]').getByRole("button", { name: "Settings…" }).click();
  const settings = page.locator('[data-settings-page="machines"]');
  await expect(settings.locator("[data-machine-relay-warning]")).toContainText("5 GB");
  await expect(settings.locator('[data-machines-summary-row="relay"]')).toContainText("30 GB");
  if (process.env.RELAY_PROOF_DIR) await page.screenshot({ path: `${process.env.RELAY_PROOF_DIR}/machines.png` });
});
