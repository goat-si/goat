// UX audit (docs/design/ux-bug-audit-plan.md): the live "Working for" line and tool activity lines above a running
// turn are read all day, so their text meets WCAG 2.2 AA (4.5:1) in Light and Dark. GOAT 1 drew them at 85% opacity
// (WorkLog.tsx:81, TimelineWorkGroupRows.tsx:362 @ origin/dev), which axe measured at 3.69:1 Light and 4.23:1 Dark.
import { expect, test, type Locator } from "@playwright/test";

// The painted contrast a person sees: text color composited over the first opaque ancestor background, every CSS
// color form (oklab, color-mix) normalized through a canvas.
async function contrast(text: Locator): Promise<number> {
  return text.evaluate((el) => {
    const ctx = document.createElement("canvas").getContext("2d")!;
    const rgba = (css: string) => {
      ctx.clearRect(0, 0, 1, 1);
      ctx.fillStyle = "#000";
      ctx.fillStyle = css;
      ctx.fillRect(0, 0, 1, 1);
      const d = ctx.getImageData(0, 0, 1, 1).data;
      return [d[0]!, d[1]!, d[2]!, d[3]! / 255] as const;
    };
    let bgEl: Element | null = el;
    let bg = rgba("#fff");
    while (bgEl) {
      const c = rgba(getComputedStyle(bgEl).backgroundColor);
      if (c[3] >= 0.99) { bg = c; break; }
      bgEl = bgEl.parentElement;
    }
    const style = getComputedStyle(el);
    const fg = rgba(style.color);
    const alpha = fg[3] * Number(style.opacity);
    const mix = [0, 1, 2].map((i) => fg[i]! * alpha + bg[i]! * (1 - alpha));
    const lum = (c: readonly number[]) => {
      const lin = c.map((v) => { const s = v / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; });
      return 0.2126 * lin[0]! + 0.7152 * lin[1]! + 0.0722 * lin[2]!;
    };
    const [a, b] = [lum(mix), lum(bg)].sort((x, y) => y - x);
    return (a! + 0.05) / (b! + 0.05);
  });
}

for (const scheme of ["light", "dark"] as const) {
  test(`running turn's Working and tool lines meet 4.5:1 in ${scheme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/?fake=1NEM-1");
    const working = page.getByText(/^Working for /);
    const toolLine = page.getByText("Running bun", { exact: true });
    await expect(working).toBeVisible();
    await expect(toolLine).toBeVisible();
    expect(await contrast(working)).toBeGreaterThanOrEqual(4.5);
    expect(await contrast(toolLine)).toBeGreaterThanOrEqual(4.5);
  });
}
