import { expect, test, type Locator } from "@playwright/test";
import { mkdirSync } from "node:fs";

const out = `${process.env.HOME}/.cache/goat2/scratch/ux/fix-contrast`;
mkdirSync(out, { recursive: true });

async function painted(locator: Locator) {
  return locator.evaluate((element) => {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 1;
    const ctx = canvas.getContext("2d", { willReadFrequently: true })!;
    const color = (value: string) => {
      ctx.clearRect(0, 0, 1, 1);
      ctx.fillStyle = value;
      ctx.fillRect(0, 0, 1, 1);
      return Array.from(ctx.getImageData(0, 0, 1, 1).data).map((x, i) => i === 3 ? x / 255 : x);
    };
    const over = (a: number[], b: number[]) => {
      const alpha = a[3] + b[3] * (1 - a[3]);
      if (alpha === 0) return [0, 0, 0, 0];
      return [0, 1, 2].map((i) => (a[i] * a[3] + b[i] * b[3] * (1 - a[3])) / alpha).concat(alpha);
    };
    const chain: Element[] = [];
    for (let node: Element | null = element; node; node = node.parentElement) chain.push(node);
    let background = [0, 0, 0, 0];
    let foreground = color(getComputedStyle(element).color);
    for (const node of chain) {
      const style = getComputedStyle(node);
      const layer = color(style.backgroundColor);
      background = over(background, layer);
      foreground = over(foreground, layer);
      background[3] *= Number(style.opacity);
      foreground[3] *= Number(style.opacity);
    }
    background = over(background, [255, 255, 255, 1]);
    foreground = over(foreground, [255, 255, 255, 1]);
    const luminance = (rgb: number[]) => rgb.slice(0, 3).map((v) => { const x = v / 255; return x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4; }).reduce((sum, v, i) => sum + v * [0.2126, 0.7152, 0.0722][i], 0);
    const l1 = luminance(foreground), l2 = luminance(background);
    return { contrast: (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05), fontSize: parseFloat(getComputedStyle(element).fontSize) };
  });
}

for (const theme of ["light", "dark"] as const) for (const width of [1440, 768]) {
  test(`${theme} ${width} Settings Machines contrast`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
    await page.goto("/?fake=1");
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    await page.getByRole("button", { name: /Computers,.*Open Machines settings/ }).click();
    const settings = page.locator('[data-settings-page="machines"]');
    const elements = { reachable: settings.getByText("Reachable from", { exact: true }), chip: settings.getByText("Same network", { exact: true }), badge: settings.locator('[data-planned-tag="machines-connect"]') };
    for (const item of Object.values(elements)) await expect(item).toBeVisible();
    await elements.reachable.scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${out}/${process.env.CONTRAST_STAGE ?? "after"}-${theme}-${width}.png`, animations: "disabled" });
    const measurements = { reachable: await painted(elements.reachable), chip: await painted(elements.chip), badge: await painted(elements.badge) };
    console.log(`${theme} ${width} ${JSON.stringify(measurements)}`);
    for (const measurement of Object.values(measurements)) expect.soft(measurement.contrast).toBeGreaterThanOrEqual(4.5);
    expect.soft(measurements.badge.fontSize).toBeGreaterThanOrEqual(12);
  });
}
