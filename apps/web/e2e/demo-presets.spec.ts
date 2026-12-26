import { expect, test } from "@playwright/test";

// #4675: `?demo=` puts the demo host into the states the specs reach through window.__goat2FakeHost hooks, so a
// browser that only navigates (GOAT's built-in tab) reaches them too.
test.beforeEach(async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
});

test("demo=lan-off: the live Connections on this network switch, off", async ({ page }) => {
  await page.goto("/?fake=1&demo=lan-off");
  await page.locator("[data-bot-home-dock]").getByRole("button", { name: "This computer, 1 of 1 online. Open Machines settings", exact: true }).click();
  const toggle = page.locator('[data-settings-page="machines"] [data-machine-control="lan-connections"]');
  await expect(toggle).toBeEnabled();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await page.goto("/?fake=1&demo=lan");
  await page.locator("[data-bot-home-dock]").getByRole("button", { name: "This computer, 1 of 1 online. Open Machines settings", exact: true }).click();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
});

test("demo=phones: Settings > Machines lists Devices with Pair a device", async ({ page }) => {
  await page.goto("/?fake=1");
  await page.locator("[data-bot-home-dock]").getByRole("button", { name: "This computer, 1 of 1 online. Open Machines settings", exact: true }).click();
  await expect(page.locator('[data-settings-page="machines"] [data-phones]')).toHaveCount(0);
  await page.goto("/?fake=1&demo=phones");
  await page.locator("[data-bot-home-dock]").getByRole("button", { name: "This computer, 1 of 1 online. Open Machines settings", exact: true }).click();
  const devices = page.locator('[data-settings-page="machines"] [data-phones]');
  await expect(devices).toContainText("No paired devices.");
  await expect(devices.getByRole("button", { name: "Pair a device" })).toBeVisible();
});

test("demo=fleet-rows: the Computers card lists the preset machines", async ({ page }) => {
  await page.goto("/?fake=1&demo=fleet-rows");
  const computers = page.getByRole("region", { name: "Computers" });
  await expect(computers).toContainText("2/2 online");
  await expect(computers.getByRole("listitem")).toHaveCount(2);
  await expect(computers.getByRole("listitem").nth(0)).toContainText("Full Mac");
  await expect(computers.getByRole("listitem").nth(1)).toContainText("Quiet Mac");
});

test("demo=phone-scan: the demo phone scans the QR and waits with its code", async ({ page }) => {
  await page.goto("/?fake=1&demo=phone-scan");
  await page.locator("[data-bot-home-dock]").getByRole("button", { name: "This computer, 1 of 1 online. Open Machines settings", exact: true }).click();
  const devices = page.locator('[data-settings-page="machines"] [data-phones]');
  await devices.getByRole("button", { name: "Pair a device" }).click();
  await expect(devices.locator("[data-phone-invite] svg title")).toHaveText("Pairing QR code");
  const waiting = devices.locator("[data-phone-pairing]");
  await expect(waiting).toContainText("Demo iPhone wants to connect");
  await expect(waiting.getByLabel("Pairing code")).toHaveText("482 913");
  await waiting.getByRole("button", { name: "Accept" }).click();
  await expect(devices.locator("[data-phone]")).toContainText("iOS · Connected now");
});

test("an unknown preset fails loudly instead of showing the default demo", async ({ page }) => {
  await page.goto("/?fake=1&demo=phones,nope");
  const screen = page.locator("[data-root-error-boundary]");
  await expect(screen).toBeVisible();
  await expect(screen).toContainText('Unknown demo preset "nope"');
});
