// Edit on a sent message follows the host's status in the whole app: a reconnect whose host_status comes late must bring
// Edit back beside Fork and Copy with no other change on the page. CAPTURE_EDIT_SHOTS=<dir> also writes the hover bar.
import { expect, test } from "@playwright/test";

interface HeldStatusHost { holdHostStatus(): void; releaseHostStatus(): void; drop(): void; reconnect(): void }

for (const colorScheme of ["light", "dark"] as const) {
  test(`Edit returns once a late host status arrives (${colorScheme})`, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.emulateMedia({ colorScheme });
    await page.goto("/?fake=1NEM-1");
    await expect(page.locator("[data-goat2-timeline-root]")).toBeVisible({ timeout: 15_000 });
    const stop = page.getByRole("button", { name: "Stop", exact: true });
    if (await stop.isVisible()) await stop.click();

    const withHost = (step: "lose" | "answer") => page.evaluate((next) => {
      const fake = (window as unknown as { __goat2Fake: HeldStatusHost }).__goat2Fake;
      if (next === "answer") return fake.releaseHostStatus();
      fake.holdHostStatus();
      fake.drop();
      fake.reconnect();
    }, step);
    const bar = page.locator("[data-user-message-meta]").filter({ has: page.locator("[data-user-message-fork]") }).last();
    const edit = bar.locator("[data-user-message-edit]");

    await withHost("lose");
    await expect(edit).toHaveCount(0);
    await expect(bar.locator("[data-user-message-fork]")).toBeAttached();
    await page.waitForTimeout(1500); // the reconnect's own frames land first, so only the status can bring Edit back
    await withHost("answer");
    await page.waitForTimeout(500);

    const shots = process.env["CAPTURE_EDIT_SHOTS"];
    if (shots) {
      const row = bar.locator("xpath=ancestor::*[contains(concat(' ', @class, ' '), ' group ')][1]");
      await row.hover();
      await page.waitForTimeout(400);
      const box = (await row.boundingBox())!;
      const x = Math.max(0, box.x + box.width - 720);
      await page.screenshot({ path: `${shots}-${colorScheme}.png`, clip: { x, y: Math.max(0, box.y - 24), width: Math.min(744, 1280 - x), height: box.height + 48 } });
    }
    await expect(edit).toBeVisible();
    await expect(edit).toBeEnabled();
    await expect(bar.locator("[data-user-message-fork]")).toBeVisible();
    await expect(bar.locator("[data-message-copy]")).toBeVisible();
    await edit.click();
    await expect(page.locator("[data-user-message-editor] textarea")).toBeFocused();
  });
}
