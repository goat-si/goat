// Prompt-driven design (devlog 2026-12-11-prompt-theme-layout-slots-safe-recovery.md): one agent
// appearance.theme_set with colors and layout slots restyles the app; the protected review bar shows the host's
// countdown; Settings > Appearance offers the prompt row, Recent themes and Reset. Light and dark, before and after,
// captured for the PR (GOAT2_APPEARANCE_SHOTS=<dir>).
import { expect, test, type Page } from "@playwright/test";

const SHOTS = process.env["GOAT2_APPEARANCE_SHOTS"];

async function shot(page: Page, name: string) {
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/${name}.png` });
}

async function chooseMode(page: Page, label: "Light" | "Dark") {
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitemradio", { name: label }).click();
  await page.keyboard.press("Escape");
}

async function agentTheme(page: Page) {
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { opts: { now: () => string }; agentAppearanceWrite: (c: unknown, ms: number) => unknown } }).__goat2Fake;
    const hostNow = Date.parse(fake.opts.now());
    fake.agentAppearanceWrite(
      {
        theme: {
          id: "warm-paper",
          label: "Warm Paper",
          appearance: "light",
          colors: { canvas: "#f7f1e3", surface: "#fbf7ee", text: "#2b2620", accent: "#9a4f1c", accentForeground: "#ffffff", sidebar: "#efe6d2", sidebarForeground: "#2b2620" },
          variants: {
            light: { canvas: "#f7f1e3", surface: "#fbf7ee", text: "#2b2620", accent: "#9a4f1c", accentForeground: "#ffffff", sidebar: "#efe6d2", sidebarForeground: "#2b2620" },
            dark: { canvas: "#1d1a16", surface: "#24201b", text: "#efe6d8", accent: "#d08a4f", accentForeground: "#1d1a16", sidebar: "#191612", sidebarForeground: "#efe6d8" },
          },
          updatedAt: new Date(hostNow).toISOString(),
        },
        layout: { composerStyle: "docked", toolbarDensity: "compact", cornerRadius: "soft", chatWidth: "narrow", toolbarVisibility: { voice: false } },
      },
      // The fake host's clock is frozen; give the bar a real 15 s from now.
      Date.now() - hostNow + 15_000,
    );
  });
}

for (const mode of ["Light", "Dark"] as const) {
  test(`one theme_set call restyles colors and layout, under a protected review (${mode})`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/?fake=1NEM-1");
    await chooseMode(page, mode);
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await expect(page.locator("[data-goat2-composer]").first()).toBeVisible();
    await shot(page, `thread-${mode.toLowerCase()}-before`);

    await agentTheme(page);
    const root = page.locator("html");
    await expect(root).toHaveAttribute("data-composer-style", "docked");
    await expect(root).toHaveAttribute("data-corner-radius", "soft");
    await expect(root).toHaveAttribute("data-toolbar-hidden", "voice");
    await expect(root).toHaveAttribute("data-chat-width", "narrow");
    await expect(root).toHaveAttribute("data-theme-palette", "warm-paper");
    // The slots reach the painted composer: voice hidden, attach still there, docked corners square.
    await expect(page.locator("[data-goat2-composer] [data-composer-voice]").first()).toBeHidden();
    await expect(page.locator("[data-goat2-composer] [data-composer-attach]").first()).toBeVisible();
    await expect
      .poll(() => page.locator('[data-goat2-composer] [data-slot="composer-host"]').first().evaluate((el) => getComputedStyle(el).borderBottomLeftRadius))
      .toBe("0px");
    // Send stays: layout slots can never hide it.
    await expect(page.locator("[data-goat2-composer] [data-composer-primary-action]").first()).toBeVisible();
    // The review bar sits in its own element under <html>, outside <body>.
    const guard = page.locator("html > goat2-appearance-guard");
    await expect(guard).toHaveCount(1);
    await expect.poll(() => guard.evaluate((el) => el.getBoundingClientRect().height)).toBeGreaterThan(0);
    await shot(page, `thread-${mode.toLowerCase()}-after-review`);

    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    await page.locator("[data-settings-nav]").getByText("Appearance", { exact: true }).click();
    await expect(page.locator("[data-appearance-prompt]")).toBeVisible();
    await expect(page.locator("[data-appearance-mood]")).toHaveCount(4);
    await expect(page.locator("[data-appearance-history]")).toBeVisible();
    await expect(page.locator("[data-appearance-snapshot]")).toHaveCount(1);
    await expect(page.locator("[data-appearance-reset-button]")).toBeVisible();
    await shot(page, `settings-appearance-${mode.toLowerCase()}`);
  });
}
