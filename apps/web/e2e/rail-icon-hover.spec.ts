import { expect, test, type Locator, type Page } from "@playwright/test";
import type { FleetSnapshot } from "@goat2/contracts-rs";

// Sample the most contrasting ink inside the glyph's bounds. A button background change alone
// cannot satisfy the rendered-pixel assertion, especially on the already selected Threads page.
async function inkLevel(page: Page, glyph: Locator, dark: boolean): Promise<number> {
  const png = (await glyph.screenshot()).toString("base64");
  return page.evaluate(async ({ png, dark }) => {
    const bytes = Uint8Array.from(atob(png), (c) => c.charCodeAt(0));
    const bitmap = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
    const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
    const ctx = canvas.getContext("2d");
    if (!ctx) throw new Error("No 2D canvas");
    ctx.drawImage(bitmap, 0, 0);
    const { data } = ctx.getImageData(0, 0, bitmap.width, bitmap.height);
    bitmap.close();
    const levels: number[] = [];
    for (let i = 0; i < data.length; i += 4) {
      levels.push(0.2126 * data[i]! + 0.7152 * data[i + 1]! + 0.0722 * data[i + 2]!);
    }
    levels.sort((a, b) => dark ? b - a : a - b);
    const ink = levels.slice(0, Math.max(1, Math.ceil(levels.length * 0.04)));
    return ink.reduce((sum, level) => sum + level, 0) / ink.length;
  }, { png, dark });
}

for (const theme of ["light", "dark"] as const) {
  test(`workspace rail highlights actual glyphs in ${theme} mode`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
    await page.addInitScript(() => localStorage.setItem("goat2.ui.v1", JSON.stringify({
      railPrefs: { order: [], shown: ["fleet", "activity", "scheduled"], hidden: [] },
    })));
    await page.goto("/?fake=");
    const button = (id: string) => page.locator(`[data-rail-icon="${id}"] [data-rail-hover-target]`);
    await button("rail:more").click();
    await page.locator('[data-rail-option="reviewer"]').click();
    await page.keyboard.press("Escape");
    await button("rail:threads").click();
    await expect(button("rail:threads")).toHaveAttribute("aria-current", "page");
    await page.evaluate(() => {
      const fake = (window as unknown as { __goat2FakeHost: {
        enableArtifacts(): void; fleetSnapshot(): FleetSnapshot; showFleetSnapshot(snapshot: FleetSnapshot): void;
      } }).__goat2FakeHost;
      fake.enableArtifacts();
      const snapshot = fake.fleetSnapshot();
      fake.showFleetSnapshot({ ...snapshot, machines: snapshot.machines.map((m) => m.sample ? {
        ...m, sample: { ...m.sample, pressure: { ...m.sample.pressure, level: "critical",
          reasons: [{ signal: "memory", level: "critical", message: "High memory pressure" }] } },
      } : m) });
    });
    const targets = [
      button("rail:main"), button("rail:bot:reviewer"), button("rail:threads"), button("rail:more"),
      button("decisions"), button("usage"), button("pullRequests"), button("memory"), button("scheduled"), button("fleet"), button("artifacts"),
      page.locator("[data-host-pressure]"), page.locator('[data-fleet-update-trigger="sidebar"]'), button("rail:account"),
    ];
    const measurements = [];
    for (const target of targets) {
      await page.mouse.move(280, 140);
      const glyph = target.locator(":scope > svg, [data-bot-face] > :first-child, [data-rail-account-avatar] > :first-child");
      await expect(glyph).toHaveCSS("filter", "none");
      const before = await inkLevel(page, glyph, theme === "dark");
      await target.hover();
      await expect(glyph).toHaveCSS("filter", theme === "dark" ? "brightness(1.28)" : "brightness(0.72)");
      const after = await inkLevel(page, glyph, theme === "dark");
      const label = await target.getAttribute("aria-label");
      measurements.push({ label, before, after });
      expect(theme === "dark" ? after - before : before - after, label ?? "rail glyph").toBeGreaterThan(1);
    }
    await test.info().attach("rail-glyph-ink", { body: JSON.stringify(measurements), contentType: "application/json" });
    const planned = button("activity");
    await expect(planned).toHaveAttribute("aria-disabled", "true");
    await planned.hover();
    await expect(planned.locator("svg")).toHaveCSS("filter", "none");
  });
}
