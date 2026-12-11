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

// A full warm "paper and ink" look: every surface role, so the whole app visibly changes.
const LIGHT = {
  canvas: "#f6efe2", surface: "#fbf6ec", surfaceRaised: "#efe4d0", surfaceOverlay: "#fdf9f1",
  chrome: "#e9dcc4", sidebar: "#efe3cc", sidebarForeground: "#2d2418", sidebarBorder: "#d9c7a6",
  text: "#2d2418", mutedForeground: "#6b5a43", border: "#dccbab",
  accent: "#a34a17", accentForeground: "#ffffff", messageSurface: "#f1e6d3",
  codeBackground: "#efe4d0", codeForeground: "#2d2418",
};
const DARK = {
  canvas: "#1b1612", surface: "#241d17", surfaceRaised: "#2e251d", surfaceOverlay: "#2a221b",
  chrome: "#120e0b", sidebar: "#16110d", sidebarForeground: "#f0e4d2", sidebarBorder: "#3b2f24",
  text: "#f0e4d2", mutedForeground: "#bfa98c", border: "#3b2f24",
  accent: "#e08a4c", accentForeground: "#1b1612", messageSurface: "#2b231b",
  codeBackground: "#241d17", codeForeground: "#f0e4d2",
};

async function agentTheme(page: Page) {
  await page.evaluate(({ LIGHT, DARK }) => {
    const fake = (window as unknown as { __goat2Fake: { opts: { now: () => string }; agentAppearanceWrite: (c: unknown, ms: number) => unknown } }).__goat2Fake;
    const hostNow = Date.parse(fake.opts.now());
    fake.agentAppearanceWrite(
      {
        theme: {
          id: "warm-paper",
          label: "Warm Paper",
          appearance: "light",
          colors: LIGHT,
          variants: { light: LIGHT, dark: DARK },
          updatedAt: new Date(hostNow).toISOString(),
        },
        layout: {
          composerStyle: "docked",
          toolbarDensity: "compact",
          cornerRadius: "soft",
          sidebarStyle: "compact",
          chatWidth: "narrow",
          toolbarVisibility: { voice: false },
        },
      },
      // The fake host's clock is frozen; give the bar a real 15 s from now.
      Date.now() - hostNow + 15_000,
    );
  }, { LIGHT, DARK });
}

function hexToRgb(hex: string): string {
  const n = Number.parseInt(hex.slice(1), 16);
  return `rgb(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255})`;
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
    // The colors reach every surface, not just the composer: the main well, the sidebar sheet and the composer card.
    const palette = mode === "Light" ? LIGHT : DARK;
    const bg = (selector: string) =>
      page.locator(selector).first().evaluate((el) => getComputedStyle(el).backgroundColor);
    await expect.poll(() => bg("[data-main-well]")).toBe(hexToRgb(palette.canvas));
    await expect.poll(() => bg("[data-workspace-bg], [data-card]")).toBe(hexToRgb(palette.sidebar));
    await expect.poll(() => bg('[data-goat2-composer] [data-slot="composer-host"]')).toBe(hexToRgb(palette.surface));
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
