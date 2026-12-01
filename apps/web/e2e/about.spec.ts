// P6-A: Settings › About in the web app. The Dev app's preload hands the page its build stamp (window.goat2Host.build);
// here a page with that stamp and no host yet stands in for GOAT 2 (Dev) before the host has started, and the fake host
// for a page with no stamp. The notices come from the Vite dev server's /third-party-licenses.json (v1's generator).
import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const out = join(import.meta.dirname, "out");
mkdirSync(out, { recursive: true });

async function openAbout(page: Page) {
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await page.locator("[data-settings-nav]").getByRole("button", { name: "About" }).click();
  await expect(page.locator('[data-settings-page="about"]')).toBeVisible();
}

test("About shows the Dev build stamp, says updates are not available, and lists the open-source notices", async ({ page }) => {
  await page.addInitScript(() => {
    (window as unknown as { goat2Host: unknown }).goat2Host = {
      wsUrl: null, token: "t", build: { commit: "53ef8fac7771", branch: "goat2", builtAt: "2026-11-30T10:00:00.000Z", dirty: true },
    };
  });
  await page.setViewportSize({ width: 1600, height: 1000 });
  await page.goto("/");
  await openAbout(page);
  const about = page.locator('[data-settings-page="about"]');
  await expect(about.getByRole("button", { name: "Copy version 53ef8fac7771+dirty" })).toBeVisible();
  await expect(about).toContainText("Branch goat2, built");
  await expect(about).toContainText("Automatic updates are not available in this build.");
  await page.screenshot({ path: join(out, "about.png") });

  await about.getByRole("button", { name: "View licenses" }).click();
  await expect(about).toContainText("Third-party notices");
  await expect(about.getByText(/^\d+ notices$/)).toBeVisible({ timeout: 30_000 });
  const count = Number((await about.getByText(/^\d+ notices$/).textContent())!.split(" ")[0]);
  expect(count).toBeGreaterThan(100);
  // A custom notice read from a lifted notice file, and a package notice from apps/web's dependencies.
  await expect(about.getByRole("button", { name: /^Pretendard/ })).toBeVisible();
  await about.getByRole("button", { name: "Search open-source licenses" }).click();
  await about.getByRole("searchbox", { name: "Search open-source licenses" }).fill("react-markdown");
  await expect(about.getByText(/^1 of \d+$/)).toBeVisible();
  await about.getByRole("button", { name: /^react-markdown/ }).click();
  await expect(about.locator("pre")).toBeVisible();
  await expect(about.locator("pre")).toContainText("MIT License");
  // The panel opens with v1's height transition: shoot once it has grown to the notice.
  await expect.poll(async () => (await about.locator('[data-slot="collapsible-panel"]').boundingBox())?.height ?? 0).toBeGreaterThan(200);
  await page.screenshot({ path: join(out, "about-licenses.png") });
  await about.getByRole("button", { name: "About", exact: true }).click();
  await expect(about.getByRole("button", { name: "View licenses" })).toBeVisible();
});

test("a page with no build stamp says so", async ({ page }) => {
  await page.setViewportSize({ width: 1600, height: 1000 });
  await page.goto("/?fake=1NEM-1");
  await openAbout(page);
  const about = page.locator('[data-settings-page="about"]');
  await expect(about.getByRole("button", { name: "Copy version unknown" })).toBeVisible();
  await expect(about).toContainText("No build stamp: this page is not running in the GOAT 2 app.");
});
