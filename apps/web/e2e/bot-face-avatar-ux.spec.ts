import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";

async function saveShot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  if (!dir) return;
  mkdirSync(dir, { recursive: true });
  await page.waitForTimeout(180);
  await page.screenshot({ path: `${dir}/${name}.png` });
}

for (const scheme of ["light", "dark"] as const) {
  test(`bot face presets, AI avatar generation, upload & quiet right-sidebar work (${scheme})`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.emulateMedia({ colorScheme: scheme });

    // Provide deterministic BYOS + BYOK media-gen capabilities for the Generate with AI tab.
    await page.route("**/api/media-gen/capabilities", async (route) => {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          models: [
            {
              provider: "local_cli",
              modelId: "nano-banana",
              displayName: "Nano Banana",
              kind: "image",
              operations: ["generate_image"],
              configured: true,
              maxReferenceImages: 0,
              supportsTransparentBackground: false,
              supportsMask: false,
              supportsSvg: false,
              supportsFirstFrame: false,
              supportsLastFrame: false,
              maxKeyframes: 0,
              supportsAudio: false,
              supportsVideoEdit: false,
              supportsVideoExtend: false,
              aspectRatios: ["1:1"],
              resolutions: ["1024x1024"],
              durationsSeconds: [],
            },
            {
              provider: "openai",
              modelId: "gpt-image-1.5",
              displayName: "GPT Image 1.5",
              kind: "image",
              operations: ["generate_image"],
              configured: true,
              maxReferenceImages: 1,
              supportsTransparentBackground: true,
              supportsMask: false,
              supportsSvg: false,
              supportsFirstFrame: false,
              supportsLastFrame: false,
              maxKeyframes: 0,
              supportsAudio: false,
              supportsVideoEdit: false,
              supportsVideoExtend: false,
              aspectRatios: ["1:1"],
              resolutions: ["1024x1024"],
              durationsSeconds: [],
            },
          ],
        }),
      });
    });

    await page.goto("/?fake=2R-1");
    await expect.poll(() => page.evaluate(() => document.documentElement.classList.contains("dark"))).toBe(
      scheme === "dark",
    );

    const inspector = page.locator("[data-bot-inspector]").first();
    await expect(inspector).toBeVisible();

    // 1. Quiet chat + clear right-sidebar worker visibility.
    await saveShot(page, `web-bot-home-${scheme}`);

    // Expose a loopback HTTP host endpoint after fake-host mount so Generate with AI hits our intercepted capabilities route.
    await page.evaluate(() => {
      (window as unknown as { goat2Host?: { wsUrl: string; token: string } }).goat2Host = {
        wsUrl: "ws://127.0.0.1:4242/ws",
        token: "e2e-token",
      };
    });

    // 2. Click hero face to open inline BotFacePicker -> richer presets + state previews.
    const faceTrigger = inspector.locator("[data-inspector-face-btn]").first();
    await expect(faceTrigger).toBeVisible();
    await faceTrigger.click();

    const picker = inspector.locator("[data-inspector-face-editor] [data-bot-face-picker]");
    await expect(picker).toBeVisible();
    await expect(picker.locator('button[data-shape="cat"]')).toBeVisible();
    await expect(picker.locator('button[data-shape="star"]')).toBeVisible();
    await expect(picker.locator('button[data-shape="clover"]')).toBeVisible();
    await expect(picker.locator('button[data-shape="ghost"]')).toBeVisible();

    await picker.locator('button[data-face-preview-state="working"]').click();
    await picker.locator('button[data-shape="cat"]').click();
    await saveShot(page, `web-face-picker-presets-${scheme}`);

    // 3. Switch to Generate with AI tab -> BYOS + BYOK models + style chips.
    await picker.locator('button[data-face-tab="generate"]').click();
    await expect(picker.locator('[data-face-panel="generate"]')).toBeVisible();
    await expect(picker.getByText("Nano Banana (BYOS)")).toBeVisible();
    await expect(picker.getByText("GPT Image 1.5")).toBeVisible();
    await saveShot(page, `web-face-picker-ai-${scheme}`);

    // 4. Switch to Upload tab -> upload dropzone.
    await picker.locator('button[data-face-tab="upload"]').click();
    await expect(picker.locator('[data-face-panel="upload"]')).toBeVisible();
    await saveShot(page, `web-face-picker-upload-${scheme}`);
  });
}
