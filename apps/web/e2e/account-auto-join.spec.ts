import { expect, test } from "@playwright/test";
import path from "node:path";

const shotDir = process.env.GOAT2_SHOT_DIR;

test("Machine A 1-click account-join approval dock renders in Light & Dark and approves cleanly", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (err) => errors.push(err.message));

  await page.setViewportSize({ width: 1280, height: 800 });

  for (const scheme of ["dark", "light"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await page.goto("/?fake=account-join-dock");
    const dock = page.locator("[data-account-join-dock]");
    await expect(dock).toBeVisible();
    await expect(dock).toContainText("MacBook Pro (Work)");
    await expect(dock).toContainText("owner@trygoat.ai");
    await expect(dock).toContainText("8D65 E213");
    if (shotDir) {
      await page.screenshot({ path: path.join(shotDir, `machine-a-approval-dock-${scheme}.png`) });
    }
  }

  await page.locator('[data-account-join-dock] [data-admission-action="allow"]').click();
  await expect(page.locator("[data-account-join-dock]")).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("Machine B automatic Pen mesh join states render cleanly in Light & Dark", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (err) => errors.push(err.message));

  await page.setViewportSize({ width: 1280, height: 800 });

  for (const [scene, selector, expectedText] of [
    ["auth-gate-mesh-pending", '[data-auth-gate-mesh-join="pending_approval"]', "8D65 E213"],
    // P15-9: Pen's shape (QR fields, no account id) draws the approval QR and its six-digit code.
    ["auth-gate-mesh-pending-qr", "[data-mesh-join-qr-value]", ""],
    ["auth-gate-mesh-pending-qr", "[data-mesh-join-verify-code]", "482 913"],
    ["auth-gate-mesh-waiting", '[data-auth-gate-mesh-join="waiting_for_online_member"]', "Waiting"],
    ["auth-gate-mesh-conflict", '[data-auth-gate-mesh-join="conflict_non_solo"]', "paired devices"],
    // #6233: a fleet of several machines while the account holds another one; the way to keep it is shown.
    ["auth-gate-mesh-conflict-fleet", "[data-mesh-join-keep-fleet]", "okba5czyc4rerrylhwwstw46om"],
  ] as const) {
    for (const scheme of ["dark", "light"] as const) {
      await page.emulateMedia({ colorScheme: scheme });
      await page.goto(`/?fake=${scene}`);
      const panel = page.locator(selector);
      await expect(panel).toBeVisible();
      await expect(panel).toContainText(expectedText);
      if (scene === "auth-gate-mesh-waiting") {
        await expect(panel).toContainText("Browser sign-in complete");
        await expect(panel.locator("[data-mesh-join-use-local]")).toBeEnabled();
      }
      if (shotDir) {
        await page.screenshot({ path: path.join(shotDir, `machine-b-${scene}-${scheme}.png`) });
      }
      if (scene === "auth-gate-mesh-waiting") {
        await panel.locator("[data-mesh-join-use-local]").click();
        await expect(page.locator("[data-cloud-auth-gate]")).toHaveCount(0);
        await expect(page.locator("[data-auth-gate-mesh-join]")).toHaveCount(0);
      }
    }
  }

  expect(errors).toEqual([]);
});
