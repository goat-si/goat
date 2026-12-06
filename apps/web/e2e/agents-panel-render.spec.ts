// goat2_ts_agents_panel_render (owner bug 2026-12-05, Nightly 20261205.1): the right panel's subagent detail on the
// demo host's "agents-running" scene (demoWorld.ts withRunningSubagents): a subagent 46m 17s into a round that a
// two-character follow-up ("ㄱㄱ") started. GOAT2_AGENTS_SHOT_DIR=<dir> keeps the screenshots for the lane report.
import { expect, test, type Page } from "@playwright/test";

const SHOT_DIR = process.env.GOAT2_AGENTS_SHOT_DIR;
/** The demo boards' clock (demoWorld.ts DEMO_NOW): the scene's subagent is 46m 17s into its round at this time. */
const DEMO_NOW = new Date(2026, 10, 28, 15, 41, 0);

async function openRunningSubagent(page: Page) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=agents-running");
  await expect(page.locator('[data-timeline="t-coordinator"]')).toBeVisible();
  await page.waitForTimeout(500);
  const tabbar = page.locator("[data-right-panel-tabbar]");
  if (!(await tabbar.isVisible())) await page.locator("[data-window-controls]").getByRole("button", { name: "Toggle right panel" }).click();
  const agentsTab = tabbar.getByRole("tab", { name: /^Agents/ });
  if (!(await agentsTab.isVisible())) {
    await page.getByRole("button", { name: "Toggle thread details panel" }).click();
    const details = page.getByRole("dialog", { name: "Thread details" });
    await expect(details).toBeVisible();
    await details.getByRole("button", { name: /agents/i }).first().click();
  }
  await agentsTab.click();
  const row = page.locator('[data-agent-row="thread:t-sub-audit"]');
  await expect(row).toBeVisible();
  await row.getByRole("button").first().click();
  const detail = page.getByLabel("Agent detail");
  await expect(detail).toBeVisible();
  await expect(detail.locator("[data-goat2-timeline-root]")).toBeVisible();
  // The scene's clock from here on (Date.now() fixed, timers running): every elapsed label reads from DEMO_NOW.
  await page.clock.setFixedTime(DEMO_NOW);
  await page.waitForTimeout(1200);
  return detail;
}

const shot = (name: string, testInfo: { outputPath: (name: string) => string }) => SHOT_DIR ? `${SHOT_DIR}/${name}` : testInfo.outputPath(name);

test("subagent detail: formatted duration, a subtitle about the agent, Scroll to end off the text", async ({ page }, testInfo) => {
  const detail = await openRunningSubagent(page);
  const column = page.locator("[data-right-panel-column]");
  await column.screenshot({ path: shot("agents-detail.png", testInfo) });
  const header = detail.locator("header");
  // One duration in GOAT 1's format, as the timeline's "Working for 46m 17s" (was "Kepler 2777s").
  await expect(header).toContainText(/Working\s*46m 17s/);
  await expect(header).not.toContainText(/\d{3,}s/);
  await expect(detail.locator("[data-goat2-timeline-root]")).toContainText("Working for 46m 17s");
  // Clean 1-row header (name + formatted duration + stepper + Full View + Back), never the latest message ("ㄱㄱ").
  await expect(header.getByRole("button", { name: "Full View" })).toBeVisible();
  await expect(header.getByRole("button", { name: "Back" })).toBeVisible();
  await expect(header).not.toContainText("ㄱㄱ");
  // Interactive ModelChip in the subagent composer displays the child thread's model.
  await expect(detail.locator("[data-model-chip-trigger]")).toContainText(/6\.1 Sol|gpt-6\.1-sol/i);
  // GOAT 1 find-bar pager: position, then Previous and Next.
  await expect(header.locator("[data-agent-stepper-position]")).toHaveText(/^\d\/4$/);
  // Scrolled up: the Scroll to end pill shows below the timeline's text, above the composer.
  const timeline = detail.locator(".messages-timeline-scroll");
  const box = (await timeline.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.wheel(0, -400);
  const pill = detail.getByRole("button", { name: "Scroll to end" });
  await expect(pill).toBeVisible();
  await page.waitForTimeout(400);
  await column.screenshot({ path: shot("agents-detail-scrolled.png", testInfo) });
  const pillBox = (await pill.boundingBox())!;
  const viewport = (await timeline.boundingBox())!;
  expect(pillBox.y).toBeGreaterThanOrEqual(viewport.y + viewport.height - 0.5);
});
