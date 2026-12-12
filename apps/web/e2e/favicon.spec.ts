// Issue 5563: a fresh Chromium profile on local Web finds the GOAT 2 tab icon where the page declares it, the icon URL
// answers 200 with the ICO bytes, and no request for it ends in a 404.
import { expect, test } from "@playwright/test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const icon = readFileSync(join(import.meta.dirname, "..", "public", "favicon.ico"));

test("local Web declares and serves the GOAT 2 favicon with no 404", async ({ page }) => {
  const missing: string[] = [];
  page.on("response", (response) => {
    if (new URL(response.url()).pathname === "/favicon.ico" && response.status() >= 400) missing.push(`${response.status()} ${response.url()}`);
  });
  await page.goto("/?fake=1");
  const href = await page.locator('link[rel="icon"]').getAttribute("href");
  expect(href).toBe("/favicon.ico");
  const url = new URL(href!, page.url());
  expect(url.origin).toBe(new URL(page.url()).origin);
  const response = await page.request.get(url.toString());
  expect(response.status()).toBe(200);
  expect(response.headers()["content-type"]).toMatch(/^image\/(x-icon|vnd\.microsoft\.icon)/);
  expect((await response.body()).equals(icon)).toBe(true);
  const width = await page.evaluate(async (src) => {
    const image = new Image();
    image.src = src;
    await image.decode();
    return image.naturalWidth;
  }, url.toString());
  expect(width).toBeGreaterThan(0);
  expect(missing).toEqual([]);
});
