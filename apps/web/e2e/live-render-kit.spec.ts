import { expect, test, type Page } from "@playwright/test";
import {
  buildLiveVisualShellHtml, goatVizPatchMessage, htmlRenderTheme,
} from "../../../packages/v1/shared/src/htmlRender.ts";
import { GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "../../../packages/v1/shared/src/themePalettes.ts";

const report = `
<nav class="nav nav-pills" role="tablist" aria-label="Report">
  <button role="tab" id="summary-tab" aria-controls="summary" data-tab-target="summary" aria-selected="true">Summary</button>
  <button role="tab" id="detail-tab" aria-controls="detail" data-tab-target="detail">Breakdown</button>
</nav>
<section id="summary" role="tabpanel" aria-labelledby="summary-tab" data-tab-panel="summary">
  <div class="viz-grid">
    <div class="card viz-stat"><span class="viz-stat-label">Completed orders</span><strong class="viz-stat-value tabular-nums">1,284</strong><span class="viz-stat-delta">+64 this week</span></div>
    <div class="card viz-stat"><span class="viz-stat-label">Completion rate</span><strong class="viz-stat-value tabular-nums">92%</strong><div class="progress" role="progressbar" aria-label="Completion" aria-valuenow="92" aria-valuemin="0" aria-valuemax="100"><div class="progress-bar" style="width:92%"></div></div></div>
  </div>
  <div class="viz-controls">
    <label class="form-label">Period <select class="form-select"><option>Past week</option><option>Past month</option></select></label>
    <button class="btn btn-ghost cursor-interaction" data-tooltip="Includes fulfilled orders" data-tooltip-placement="bottom">About totals</button>
    <span class="viz-badge">Weekly</span>
  </div>
  <div class="table-responsive"><table class="table table-sm">
    <thead><tr><th>Region</th><th class="text-end">Orders</th></tr></thead>
    <tbody><tr><td>North</td><td class="text-end text-nowrap tabular-nums">846</td></tr><tr><td>South</td><td class="text-end text-nowrap tabular-nums">438</td></tr></tbody>
  </table></div>
  <hr><p class="text-small text-muted">Completed orders in the selected period.</p>
</section>
<section id="detail" role="tabpanel" aria-labelledby="detail-tab" data-tab-panel="detail" hidden>
  <label class="form-label">Filter <input class="form-control" type="search"></label>
  <label class="form-label">Threshold <input class="form-range" type="range"></label>
  <div class="viz-row"><label class="form-check"><input type="checkbox"> North</label><label class="form-check form-switch"><input type="checkbox" role="switch"> South</label></div>
  <button class="viz-tile" aria-pressed="true">Fulfilled</button>
  <button class="btn btn-primary btn-block">Apply filters</button>
  <p class="text-destructive" aria-live="polite"></p><span class="sr-only">End of filters</span>
</section>`;

async function openReport(page: Page, mode: "light" | "dark", width: number) {
  const palette = mode === "light" ? GOAT_LIGHT_THEME_COLORS : GOAT_DARK_THEME_COLORS;
  const theme = htmlRenderTheme(palette, mode);
  const shell = buildLiveVisualShellHtml(theme);
  await page.setViewportSize({ width, height: 900 });
  await page.setContent('<meta name="viewport" content="width=device-width,initial-scale=1"><iframe title="Orders" sandbox="allow-scripts allow-forms" style="display:block;border:0;width:100%;height:900px"></iframe>');
  await page.evaluate(({ shell, background }) => {
    document.body.style.margin = "0";
    document.body.style.background = background;
    document.querySelector("iframe")!.srcdoc = shell;
  }, { shell, background: theme.variables["--background"] });
  const frame = page.frameLocator("iframe");
  await expect(frame.locator("#goat-viz-root")).toBeAttached();
  await page.evaluate((patch) => {
    document.querySelector("iframe")!.contentWindow!.postMessage(patch, "*");
  }, goatVizPatchMessage(report, true, 1));
  await expect(frame.getByRole("tab", { name: "Summary" })).toBeVisible();
  return frame;
}

for (const mode of ["light", "dark"] as const) {
  for (const width of [320, 736, 1024]) {
    test(`offline report at ${width}px in ${mode} mode`, async ({ page }, info) => {
      const frame = await openReport(page, mode, width);
      const cards = frame.locator(".card");
      const first = (await cards.nth(0).boundingBox())!;
      const second = (await cards.nth(1).boundingBox())!;
      if (width === 320) expect(second.y).toBeGreaterThan(first.y);
      else {
        expect(second.y).toBe(first.y);
        expect(Math.abs(second.width - first.width)).toBeLessThanOrEqual(1);
      }
      const root = frame.locator("#goat-viz-root");
      expect(await root.evaluate(el => el.scrollWidth)).toBeLessThanOrEqual(width);
      await expect(frame.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "92");
      await expect(frame.locator(".tabular-nums").first()).toHaveCSS("font-variant-numeric", /tabular-nums/);
      await expect(frame.locator("td.text-end").first()).toHaveCSS("text-align", /end|right/);
      expect(await frame.locator(".text-small").evaluate(el => parseFloat(getComputedStyle(el).fontSize))).toBeGreaterThanOrEqual(11);
      await page.screenshot({ path: info.outputPath(`orders-${mode}-${width}.png`), clip: { x: 0, y: 0, width, height: Math.ceil((await root.boundingBox())!.height) } });

      await frame.getByRole("tab", { name: "Summary" }).press("ArrowRight");
      await expect(frame.getByRole("tab", { name: "Breakdown" })).toBeFocused();
      await expect(frame.getByRole("tabpanel", { name: "Summary" })).toBeHidden();
      await frame.getByRole("searchbox", { name: "Filter" }).fill("North");
      await frame.getByRole("checkbox", { name: "North" }).check();
      await frame.getByRole("switch", { name: "South" }).check();
      await frame.getByRole("slider", { name: "Threshold" }).press("ArrowRight");
      await expect(frame.getByRole("button", { name: "Fulfilled" })).toHaveAttribute("aria-pressed", "true");
      await expect(frame.locator(".btn-block")).toHaveCSS("width", `${width}px`);
      await frame.getByRole("tab", { name: "Breakdown" }).press("Home");
      await frame.getByLabel("Period").selectOption("Past month");
      await frame.getByRole("button", { name: "About totals" }).focus();
      await expect(frame.getByText("Includes fulfilled orders", { exact: true })).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(frame.getByText("Includes fulfilled orders", { exact: true })).toBeHidden();
    });
  }
}

test.describe("coarse pointer", () => {
  test.use({ hasTouch: true, isMobile: true });

  test("first tap shows the description and interactive controls have 44px targets", async ({ page }) => {
    const frame = await openReport(page, "light", 320);
    const about = frame.getByRole("button", { name: "About totals" });
    await about.tap();
    await expect(frame.getByRole("tooltip")).toBeVisible();
    for (const control of [about, frame.getByLabel("Period"), frame.getByRole("tab", { name: "Summary" })]) {
      const box = await control.evaluate(el => ({ height: el.getBoundingClientRect().height, width: el.getBoundingClientRect().width }));
      expect(box.height).toBeGreaterThanOrEqual(44);
      expect(box.width).toBeGreaterThanOrEqual(44);
    }
  });
});
