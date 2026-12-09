import { expect, test } from "@playwright/test";

test.describe("Onboarding Lane O1 pitfalls (Light & Dark, 720p & narrow split-screen)", () => {
  for (const theme of ["light", "dark"] as const) {
    test(`CloudAuthGate device-wait + handoff fits 720p and 800x600 without top clipping (${theme})`, async ({ page }) => {
      await page.addInitScript((t) => {
        localStorage.setItem("goat2.appearance.theme", t);
        if (t === "dark") document.documentElement.classList.add("dark");
        else document.documentElement.classList.remove("dark");
      }, theme);
      await page.setViewportSize({ width: 800, height: 600 });
      await page.goto("/?fake=auth-gate-device");
      await expect(page.locator("[data-auth-gate-device]")).toBeVisible();
      if (theme === "dark") await page.evaluate(() => document.documentElement.classList.add("dark"));
      await page.locator("[data-auth-gate-handoff-toggle]").click();
      await expect(page.locator("[data-auth-gate-handoff-panel]")).toBeVisible();

      // Scroll to top of overlay and verify emblem/title are NOT clipped off the top (box.y >= 0).
      await page.locator("[data-cloud-auth-gate]").evaluate((el) => { el.scrollTop = 0; });
      const titleBox = await page.locator("#cloud-auth-gate-title").boundingBox();
      expect(titleBox).not.toBeNull();
      expect(titleBox!.y).toBeGreaterThanOrEqual(0);
    });
  }

  test("CloudAuthGate waitlist invite paste normalizes pasted URLs and Unicode dashes", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 720 });
    await page.goto("/?fake=auth-gate-waitlist");
    const input = page.locator("[data-auth-gate-invite-input]");
    await expect(input).toBeVisible();
    await input.fill("https://trygoat.ai/invite?code=goat—ab12–cd34&from=email");
    await expect(input).toHaveValue("GOAT-AB12-CD34");
  });

  test("WelcomePopup supports Back navigation, reload step resume, and machine slug quick-fix", async ({ page }) => {
    await page.setViewportSize({ width: 800, height: 600 });
    await page.goto("/e2e/support/welcome/");
    await page.getByRole("button", { name: "Use without an account" }).click();

    const machineInput = page.locator("[data-identity-machine]");
    await expect(machineInput).toBeVisible();
    await machineInput.fill("My Studio Mac");
    const suggest = page.locator("[data-identity-machine-suggest]");
    await expect(suggest).toBeVisible();
    await suggest.click();
    await expect(machineInput).toHaveValue("my-studio-mac");

    await page.locator('[data-onboarding-step="j0"]').getByRole("button", { name: "Continue" }).click();
    await expect(page.locator('[data-welcome-step="machines"]')).toBeVisible();
    await page.getByRole("button", { name: "Just this computer" }).click();
    await expect(page.getByRole("region", { name: "Connect your agents" })).toBeVisible();

    // Back moves cleanly from providers -> machines -> back to providers.
    await page.getByRole("dialog", { name: "Welcome to GOAT" }).getByRole("button", { name: "Back", exact: true }).click();
    await expect(page.locator('[data-welcome-step="machines"]')).toBeVisible();
    await page.getByRole("button", { name: "Just this computer" }).click();
    await expect(page.getByRole("region", { name: "Connect your agents" })).toBeVisible();

    // Verify step persistence marker is recorded and resumes on confirmed identity reload.
    expect(await page.evaluate(() => localStorage.getItem("goat2.welcome.step"))).toBe("providers");
    await page.goto("/e2e/support/welcome/?legacy=1");
    await expect(page.getByRole("region", { name: "Connect your agents" })).toBeVisible();

    // Verify no horizontal overflow on 800x600 split-screen.
    const fitsHorizontally = await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth);
    expect(fitsHorizontally).toBe(true);
  });
});
