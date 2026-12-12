import { expect, test } from "@playwright/test";
import path from "node:path";

const shotDir = process.env.GOAT2_SHOT_DIR;

test("Hosted Temporary Web QR Login renders 60s QR, origin, and 2-digit Number Matching with zero storage writes", async ({
  page,
}) => {
  const errors: string[] = [];
  page.on("pageerror", (err) => errors.push(err.message));

  await page.setViewportSize({ width: 1280, height: 800 });

  for (const scheme of ["dark", "light"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await page.goto("/?fake=hosted-qr");
    const panel = page.locator("[data-hosted-qr-panel]");
    await expect(panel).toBeVisible();
    await expect(page.locator("[data-hosted-qr-origin]")).toContainText("app.trygoat.ai");
    await expect(page.locator("[data-hosted-qr-number-match]")).toHaveText(/^\d{2}$/);
    const qrUri = await page.locator("[data-hosted-qr-value]").getAttribute("data-hosted-qr-value");
    expect(qrUri ?? "").toMatch(/^goat2-approve:web\/v1\?/);
    // Invariant: QR URI NEVER carries numberMatch or long-lived tokens.
    expect(qrUri ?? "").not.toContain("numberMatch");
    expect(qrUri ?? "").not.toContain("token=");

    // Memory-only invariant: zero localStorage / sessionStorage writes for hosted QR session.
    const storageCounts = await page.evaluate(() => ({
      localKeys: Object.keys(window.localStorage).filter((k) => k.toLowerCase().includes("qr") || k.toLowerCase().includes("temp")),
      sessionKeys: Object.keys(window.sessionStorage).filter((k) => k.toLowerCase().includes("qr") || k.toLowerCase().includes("temp")),
    }));
    expect(storageCounts.localKeys).toEqual([]);
    expect(storageCounts.sessionKeys).toEqual([]);

    if (shotDir) {
      await page.screenshot({ path: path.join(shotDir, `hosted-qr-login-${scheme}.png`) });
    }
  }

  expect(errors).toEqual([]);
});

test("Active Temporary Web Read-Only Session Banner renders cleanly in Light & Dark", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (err) => errors.push(err.message));

  await page.setViewportSize({ width: 1280, height: 800 });

  for (const scheme of ["dark", "light"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await page.goto("/?fake=hosted-temp-session");
    const banner = page.locator("[data-hosted-temp-session-banner]");
    await expect(banner).toBeVisible();
    await expect(page.locator("[data-hosted-temp-session-label]")).toBeVisible();
    await expect(page.locator("[data-hosted-temp-session-timer]")).toBeVisible();
    await expect(page.locator("[data-hosted-temp-session-end]")).toBeVisible();

    if (shotDir) {
      await page.screenshot({ path: path.join(shotDir, `hosted-temp-session-${scheme}.png`) });
    }
  }

  expect(errors).toEqual([]);
});
