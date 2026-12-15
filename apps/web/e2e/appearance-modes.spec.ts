// Settings > Appearance color mode (PRD part6 done condition 1): Light / Dark / System repaint the rail,
// bot home, a thread and Settings at once. Asserts the painted background a person sees at points across each
// screen, not the html class.
import { expect, test, type Page } from "@playwright/test";

type Sample = { x: number; y: number; bg: string; lum: number; tag: string };

// The painted background at each point: the first ancestor with an opaque-enough background color.
async function sampleBackgrounds(page: Page): Promise<Sample[]> {
  return page.evaluate(() => {
    const parse = (value: string) => {
      const m = /rgba?\(([^)]+)\)/.exec(value);
      if (!m) return null;
      const parts = m[1]!.split(/[ ,/]+/).filter(Boolean).map(Number);
      return { r: parts[0]!, g: parts[1]!, b: parts[2]!, a: parts.length > 3 ? parts[3]! : 1 };
    };
    const lin = (c: number) => { const v = c / 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; };
    const out: Array<{ x: number; y: number; bg: string; lum: number; tag: string }> = [];
    const w = window.innerWidth, h = window.innerHeight;
    // x = 24 is the rail column; the rest is a grid over the sidebar and the main view.
    const xs = [24, ...Array.from({ length: 11 }, (_, i) => Math.round((w * (i + 1)) / 12))];
    for (const x of xs) {
      for (let gy = 1; gy < 8; gy += 1) {
        const y = Math.round((h * gy) / 8);
        let el = document.elementFromPoint(x, y) as HTMLElement | null;
        const tag = el ? el.tagName.toLowerCase() + (el.getAttribute("data-slot") ? "." + el.getAttribute("data-slot") : "") : "none";
        let color = null as ReturnType<typeof parse>;
        while (el) {
          const c = parse(getComputedStyle(el).backgroundColor);
          if (c && c.a >= 0.5) { color = c; break; }
          el = el.parentElement;
        }
        if (!color) color = parse(getComputedStyle(document.body).backgroundColor) ?? { r: 255, g: 255, b: 255, a: 1 };
        const lum = 0.2126 * lin(color.r) + 0.7152 * lin(color.g) + 0.0722 * lin(color.b);
        out.push({ x, y, bg: `rgb(${color.r}, ${color.g}, ${color.b})`, lum, tag });
      }
    }
    return out;
  });
}

async function expectPainted(page: Page, screen: string, mode: "light" | "dark") {
  const samples = await sampleBackgrounds(page);
  const wrong = samples.filter((s) => (mode === "dark" ? s.lum > 0.4 : s.lum < 0.25));
  expect(wrong.map((s) => `${screen} ${s.x},${s.y} ${s.tag} ${s.bg}`), `${screen} in ${mode}`).toEqual([]);
}

const screens: Array<{ name: string; open: (page: Page) => Promise<void> }> = [
  {
    name: "bot home",
    open: async (page) => {
      await page.locator("[data-thread-titlebar]").getByRole("link", { name: "Open GOAT Bot" }).click();
      await expect(page.getByLabel("Message GOAT")).toBeVisible();
    },
  },
  {
    name: "thread",
    open: async (page) => {
      await page.getByRole("button", { name: "Threads", exact: true }).click();
      await expect(page.locator("[data-thread-frame]")).toBeVisible();
    },
  },
  {
    name: "settings",
    open: async (page) => {
      await page.getByRole("button", { name: "Account and settings" }).click();
      await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
      await expect(page.locator("[data-settings-nav]")).toBeVisible();
    },
  },
];

async function chooseMode(page: Page, label: "Light" | "Dark" | "System") {
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitemradio", { name: label }).click();
  await page.keyboard.press("Escape");
}

test("Light / Dark / System repaint rail, bot home, thread and settings at once", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.emulateMedia({ colorScheme: "light" });
  await page.goto("/?fake=2R-1");
  await expect(page.getByLabel("Message Reviewer")).toBeVisible();

  for (const mode of ["dark", "light"] as const) {
    await chooseMode(page, mode === "dark" ? "Dark" : "Light");
    for (const screen of screens) {
      await screen.open(page);
      await expectPainted(page, screen.name, mode);
    }
  }

  // System follows the OS: switching the OS scheme repaints without touching the setting.
  await chooseMode(page, "System");
  await page.emulateMedia({ colorScheme: "dark" });
  for (const screen of screens) {
    await screen.open(page);
    await expectPainted(page, screen.name, "dark");
  }
  await page.emulateMedia({ colorScheme: "light" });
  await expect(async () => expectPainted(page, "settings", "light")).toPass({ timeout: 3000 });
});

test("dark brightness previews on the default theme and survives a reload into chat", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto("/?fake=2R-1");
  await expect(page.getByLabel("Message Reviewer")).toBeVisible();
  const openAppearance = async () => {
    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    await page.locator("[data-settings-nav]").getByText("Appearance", { exact: true }).click();
  };
  const slider = page.getByRole("slider", { name: "Dark mode brightness" });
  const html = page.locator("html");
  await openAppearance();
  await expect(slider).toHaveValue("0");
  const settings = page.locator('[data-settings-page="appearance"]');
  await expect(settings).toHaveCSS("background-color", "rgb(23, 27, 34)");
  await slider.press("End");
  await expect(html).toHaveAttribute("data-dark-brightness", "100");
  await expect(settings).not.toHaveCSS("background-color", "rgb(23, 27, 34)");
  await page.getByRole("button", { name: "Back to Reviewer (Esc)" }).click();
  await expect(page.getByLabel("Message Reviewer")).toBeVisible();
  await page.reload();
  await expect(page.getByLabel("Message Reviewer")).toBeVisible();
  await expect(html).toHaveAttribute("data-dark-brightness", "100");
  await openAppearance();
  await expect(slider).toHaveValue("100");
  await page.locator('[data-theme-option="light"]').click();
  await expect(html).not.toHaveAttribute("data-dark-brightness");
  await page.locator('[data-theme-option="dark"]').click();
  await expect(slider).toHaveValue("100");
  await page.getByRole("button", { name: "Reset dark mode brightness to default" }).click();
  await expect(slider).toHaveValue("0");
  await expect(html).not.toHaveAttribute("data-dark-brightness");
  await expect(settings).toHaveCSS("background-color", "rgb(23, 27, 34)");
});
