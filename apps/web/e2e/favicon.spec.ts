// Issue 5563: a fresh Chromium profile on local Web gets the GOAT 2 tab icon at /favicon.ico (200, the ICO bytes, no 404)
// and finds it declared in the page head.
import { expect, test } from "@playwright/test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

test("local Web serves and declares the GOAT 2 favicon with no 404", async ({ page }) => {
  const missing: string[] = [];
  page.on("response", (response) => {
    if (new URL(response.url()).pathname === "/favicon.ico" && response.status() >= 400) missing.push(`${response.status()} ${response.url()}`);
  });
  await page.goto("/?fake=1");
  const direct = await page.request.get("/favicon.ico");
  expect(direct.status()).toBe(200);
  expect(direct.headers()["content-type"]).toMatch(/^image\/(x-icon|vnd\.microsoft\.icon)/);
  const icon = readFileSync(join(import.meta.dirname, "..", "public", "favicon.ico"));
  expect((await direct.body()).equals(icon)).toBe(true);

  const href = await page.locator('link[rel="icon"]').getAttribute("href");
  expect(href).toBe("/favicon.ico");
  const url = new URL(href!, page.url());
  expect(url.origin).toBe(new URL(page.url()).origin);
  const width = await page.evaluate(async (src) => {
    const image = new Image();
    image.src = src;
    await image.decode();
    return image.naturalWidth;
  }, url.toString());
  expect(width).toBeGreaterThan(0);
  expect(missing).toEqual([]);
});
