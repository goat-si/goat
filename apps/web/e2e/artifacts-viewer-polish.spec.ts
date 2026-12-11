// Artifact viewer polish (owner 2026-12-12) on the demo host's "artifacts-gallery" scene: every kind in Preview, Code
// and Compare, in Light and Dark, plus the rail tooltip that names the new Cmd+Option+N chord. GOAT2_ARTIFACT_SHOTS
// names a folder for the evidence captures (default e2e/.results/artifacts-polish).
import { expect, test, type Page } from "@playwright/test";

const SHOTS = process.env.GOAT2_ARTIFACT_SHOTS ?? "e2e/.results/artifacts-polish";

async function openStudio(page: Page, scheme: "light" | "dark") {
  await page.emulateMedia({ colorScheme: scheme });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=artifacts-gallery");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await expect(page.locator("[data-artifacts-sidebar] [data-artifact-row]").first()).toBeVisible();
}

async function openArtifact(page: Page, title: string) {
  await page.locator("[data-artifacts-sidebar]").getByRole("button", { name: new RegExp(title) }).first().click();
  await expect(page.locator("[data-artifact-viewer] [data-artifact-title]")).toHaveText(title);
}

async function shot(page: Page, name: string) {
  // Mermaid, charts and frames settle after their first paint.
  await page.waitForTimeout(700);
  await page.screenshot({ path: `${SHOTS}/${name}.png` });
}

for (const scheme of ["light", "dark"] as const) {
  test(`capture: artifact viewer in every kind (${scheme})`, async ({ page }) => {
    await openStudio(page, scheme);
    for (const [title, slug] of [["Latency review", "markdown"], ["Sidebar flicker report", "html"], ["Weekly throughput", "chart"], ["Request path", "svg"], ["Deploy flow", "mermaid"], ["rateLimiter.ts", "code"]] as const) {
      await openArtifact(page, title);
      await shot(page, `${scheme}-${slug}-preview`);
    }
    await openArtifact(page, "rateLimiter.ts");
    await page.locator('[data-artifact-tab="code"]').click();
    await shot(page, `${scheme}-code-source`);
    await page.locator('[data-artifact-tab="diff"]').click();
    await shot(page, `${scheme}-code-diff`);
    await openArtifact(page, "Latency review");
    await page.locator('[data-artifact-tab="diff"]').click();
    await shot(page, `${scheme}-markdown-diff`);
    await page.locator('[data-artifact-compare-mode="visual"]').click();
    await expect(page.locator("[data-artifact-compare-pane]")).toHaveCount(2);
    await shot(page, `${scheme}-markdown-compare`);
    await openArtifact(page, "Request path");
    await page.locator('[data-artifact-zoom="in"]').click();
    await page.locator('[data-artifact-zoom="in"]').click();
    await expect(page.locator("[data-artifact-zoom-level]")).toHaveText("150%");
    await shot(page, `${scheme}-svg-zoomed`);
    await openArtifact(page, "Sidebar flicker report");
    await page.locator('[data-artifact-viewport-option="mobile"]').click();
    await expect(page.locator('[data-artifact-viewport][data-viewport="mobile"]')).toBeVisible();
    await shot(page, `${scheme}-html-phone`);
    // The right panel's narrow placement: a thread's side panel showing the same artifact.
    await page.setViewportSize({ width: 1024, height: 768 });
    await openArtifact(page, "Latency review");
    await shot(page, `${scheme}-markdown-narrow`);
  });

  test(`capture: rail tooltip names the rail chord (${scheme})`, async ({ page }) => {
    // Light shows the macOS chord (Option+Cmd), dark the Windows/Linux one (Ctrl+Alt).
    if (scheme === "light") await page.addInitScript(() => Object.defineProperty(Navigator.prototype, "platform", { get: () => "MacIntel" }));
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto("/?fake=artifacts-gallery");
    const threads = page.locator('[data-rail-hover-target][aria-label="Threads"]').first();
    await threads.hover();
    await expect(page.locator('[data-slot="tooltip-popup"]')).toContainText(scheme === "light" ? "⌥⌘2" : "Ctrl+Alt+2");
    await page.waitForTimeout(300);
    await page.screenshot({ path: `${SHOTS}/${scheme}-rail-tooltip.png`, clip: { x: 0, y: 0, width: 420, height: 320 } });
  });
}

