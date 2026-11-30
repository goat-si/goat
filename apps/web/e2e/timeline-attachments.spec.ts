import { homedir } from "node:os";
import { expect, test } from "@playwright/test";

// P5-U2 S24 display half: a user message's image and file attachments in the lifted v1 timeline (TimelineUserMessageRow),
// bytes served by the demo host's create_asset_url. Screenshots for the light check go to the lane scratch folder.
const OUT = homedir() + "/.cache/goat2/scratch/p5u2/timeline-attachments/";

for (const scheme of ["light", "dark"] as const) {
  test(`renders user attachment thumbnail and file chip (${scheme})`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.goto("/?fake=1NEM-1");
    await expect.poll(() => page.evaluate(() => document.documentElement.classList.contains("dark"))).toBe(scheme === "dark");
    await page.getByTestId("sidebar-settled-shelf-toggle").click();
    await page.locator('[data-sidebar-row="goat2-local:t-attachments"]').first().click();
    const timeline = page.locator('[data-timeline="t-attachments"]');
    await expect(timeline.getByText("notes.txt")).toBeVisible();
    const image = timeline.locator('img[alt="image.png"]');
    await expect(image).toBeVisible();
    await expect.poll(() => image.evaluate((img: HTMLImageElement) => img.naturalWidth)).toBeGreaterThan(0);
    await page.screenshot({ path: `${OUT}timeline-attachments-${scheme}.png` });
    // v1: a thumbnail opens the expanded image preview (ExpandedImageDialog).
    await image.click();
    const dialog = page.getByRole("dialog", { name: "image.png" });
    await expect(dialog).toBeVisible();
    await expect.poll(() => dialog.locator("img").first().evaluate((img: HTMLImageElement) => img.naturalWidth)).toBeGreaterThan(0);
    await page.screenshot({ path: `${OUT}timeline-attachments-viewer-${scheme}.png` });
    await dialog.getByRole("button", { name: "Close preview" }).click();
    await expect(dialog).toBeHidden();
  });
}
