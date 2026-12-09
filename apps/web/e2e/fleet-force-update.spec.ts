import { expect, test } from "@playwright/test";

// #4750 evidence: the Update dialog's Runtimes tab before an apply, after one whose rows waited for working
// threads (the fake host answers every unforced apply that way), and the Force update now confirmation.
test("rows that wait for working threads offer Force update now behind a confirmation", async ({ page }) => {
  await page.route("**/goat2-client/src/fleetUpdateRpc.ts*", async (route) => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /apply\(raw\)\s*\{/;
    if (!marker.test(source)) throw new Error("Fake fleet apply not found");
    const waiting =
      'if (raw.force !== true) { const ids = [...(Array.isArray(raw.serverIds) ? raw.serverIds : []), ...(Array.isArray(raw.runtimeIds) ? raw.runtimeIds : [])];' +
      ' return { openCodexOrderEnforced: true, results: ids.map((id) => ({ id, ok: true, status: "skipped", waiting: { reason: "busy", busyThreads: 2 },' +
      ' error: "2 threads are working there" })) }; }';
    await route.fulfill({ response, body: source.replace(marker, (head) => head + waiting) });
  });
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.locator('[data-fleet-update-trigger="sidebar"]').click();
  const dialog = page.locator("[data-fleet-update-dialog]");
  await expect(dialog).toBeVisible();
  await page.locator('[data-fleet-tab="runtimes"]').click();
  const toggles = page.locator("[data-fleet-machine-toggle]");
  for (let i = 0; i < (await toggles.count()); i += 1) await toggles.nth(i).click();
  const shots = process.env.GOAT2_FORCE_SHOTS;
  if (shots) await dialog.screenshot({ path: shots + "/before.png", animations: "disabled" });

  await page.locator("[data-fleet-update-apply]").click();
  await expect(page.locator('[data-row-status="waiting"]').first()).toHaveText("Waiting: 2 threads working");
  await expect(page.locator("[data-fleet-waiting]")).toBeVisible();
  if (shots) await dialog.screenshot({ path: shots + "/after-waiting.png", animations: "disabled" });

  await page.locator("[data-fleet-force-all]").click();
  const confirm = page.locator("[data-fleet-force-confirm]");
  await expect(confirm).toContainText("may be interrupted");
  if (shots) await page.screenshot({ path: shots + "/after-confirm.png", animations: "disabled" });
  await page.locator("[data-fleet-force-confirm-action]").click();
  await expect(page.locator('[data-row-status="waiting"]')).toHaveCount(0);
});

