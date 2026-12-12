// The hosted web workspace on a real phone viewport. With the page laid out at the phone's width (index.html viewport),
// a signed-in hosted visitor below 768px gets the mobile handoff banner without any forced scene, and its lite exit
// opens the mobile lite workspace; a desktop window keeps the full workspace.
import { expect, test } from "@playwright/test";

test("a phone gets the hosted mobile handoff on its own, and Continue in lite mode opens the lite workspace", async ({ browser, baseURL }) => {
  const context = await browser.newContext({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 1, baseURL });
  const page = await context.newPage();
  await page.goto("/?fake=hosted-temp-session");
  expect(await page.evaluate(() => window.innerWidth), "the page lays out at the phone's width").toBe(390);
  const handoff = page.locator("[data-hosted-mobile-handoff]");
  await expect(handoff).toBeVisible();
  await page.locator("[data-hosted-handoff-continue-lite]").tap();
  await expect(page.locator("[data-hosted-mobile-lite]")).toBeVisible();
  await expect(handoff).toHaveCount(0);
  await context.close();
});

test("a desktop window keeps the full hosted workspace", async ({ browser, baseURL }) => {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1, baseURL });
  const page = await context.newPage();
  await page.goto("/?fake=hosted-temp-session");
  await expect(page.locator("[data-hosted-host-switcher]"), "the full hosted workspace is up").toBeVisible();
  await expect(page.locator("[data-hosted-mobile-handoff]")).toHaveCount(0);
  await expect(page.locator("[data-hosted-mobile-lite]")).toHaveCount(0);
  await context.close();
});
