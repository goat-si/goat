import { expect, test, type Browser, type Page } from "@playwright/test";
import path from "node:path";
import { lowContrastText } from "./testing/contrast.ts";

// Project servers in the real page against the demo host's preset (src/host/fake-host/projectServersScene.ts): from a thread to
// the project's servers, their actions and their output. GOAT2_SHOT_DIR keeps the screenshots.
const shotDir = process.env.GOAT2_SHOT_DIR;
const PARTS = "[data-project-servers],[data-project-server-logs-sheet],[data-thread-servers-row],[data-slot=menu-popup]";

interface Fake { projectServers: { seen: Array<{ type: string; action?: string; projectId?: string; keepRunning?: boolean }>; write: (id: string, text: string) => void }; replaceProjects: (projects: unknown[]) => void }
const commands = (page: Page) => page.evaluate(() => (window as unknown as { __goat2Fake: Fake }).__goat2Fake.projectServers.seen
  .filter((frame) => frame.type !== "project_server_list" && frame.type !== "project_server_logs").map((frame) => [frame.type, frame.action ?? frame.keepRunning ?? frame.projectId]));

async function open(browser: Browser, scheme: "light" | "dark", width: number, locale = "en-US") {
  const context = await browser.newContext({ locale, colorScheme: scheme, viewport: { width, height: 900 }, deviceScaleFactor: 2 });
  const page = await context.newPage();
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto("/?fake=1NEM-1&demo=project-servers");
  await page.waitForFunction(() => Boolean((window as unknown as { __goat2Fake?: unknown }).__goat2Fake));
  await page.evaluate(() => {
    const at = "2026-12-01T00:00:00Z";
    (window as unknown as { __goat2Fake: Fake }).__goat2Fake.replaceProjects([{ id: "api-server", title: "api-server", workspaceRoot: "/work/api-server", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }]);
  });
  return { page, done: async () => { expect(errors).toEqual([]); await context.close(); } };
}
const shoot = async (page: Page, name: string) => {
  if (shotDir) await page.screenshot({ path: path.join(shotDir, name + ".png"), animations: "disabled" });
  expect(await lowContrastText(page, PARTS, "[data-project-servers]"), name).toEqual([]);
};
async function toServers(page: Page) {
  const row = page.locator("[data-thread-servers-row]");
  const toggle = page.locator("[data-thread-details-toggle]").getByRole("button").last();
  // The first page of a run also waits for the dev server to build it.
  await expect(toggle).toBeVisible({ timeout: 30_000 });
  if ((await toggle.getAttribute("aria-expanded")) !== "true") await toggle.click();
  await expect(row).toBeVisible();
  return row;
}

for (const scheme of ["light", "dark"] as const) {
  for (const width of [1440, 390]) {
    test("servers and output " + width + " " + scheme, async ({ browser }) => {
      const { page, done } = await open(browser, scheme, width);
      const name = (step: string) => step + "-" + width + "-" + scheme;
      const row = await toServers(page);
      await expect(row).toContainText("3 servers running");
      await shoot(page, name("1-thread-details"));
      await row.click();
      const card = page.locator('[data-project-servers="api-server"]');
      await expect(card.locator("[data-project-server]")).toHaveCount(5);
      // The row leads to the servers, not to the top of the page.
      await expect.poll(async () => (await card.boundingBox())?.y ?? Infinity).toBeLessThan(120);
      // Nothing leaves the card at any width.
      expect(await card.evaluate((element) => element.scrollWidth - element.clientWidth)).toBeLessThanOrEqual(0);
      await shoot(page, name("2-servers"));
      await card.getByRole("button", { name: "More actions for api" }).click();
      await expect(page.getByRole("menuitemcheckbox")).toContainText("after you quit GOAT");
      await shoot(page, name("3-menu"));
      await page.keyboard.press("Escape");
      await card.getByRole("button", { name: "Logs of api" }).click();
      const output = page.getByRole("log");
      await expect(output).toContainText("Listening on http://127.0.0.1:19002/");
      await page.evaluate(() => { (window as unknown as { __goat2Fake: Fake }).__goat2Fake.projectServers.write("srv-api", "GET /health 200\n"); });
      await expect(output).toContainText("GET /health 200");
      await shoot(page, name("4-logs"));
      await output.evaluate((element) => { element.scrollTop = 0; });
      await expect(page.getByRole("button", { name: "Jump to latest" })).toBeVisible();
      await shoot(page, name("5-logs-paused"));
      await done();
    });
  }
}

test("keep, stop, stop all and remove reach the host as the person's own commands", async ({ browser }) => {
  const { page, done } = await open(browser, "light", 1440);
  await (await toServers(page)).click();
  const item = (name: string) => page.locator('[data-project-server="srv-' + name + '"]');
  const choose = async (name: string, role: "menuitem" | "menuitemcheckbox", label: RegExp) => {
    await item(name).getByRole("button", { name: "More actions for " + name }).click();
    await page.getByRole(role, { name: label }).click();
  };
  expect(await commands(page)).toEqual([]);
  await choose("api", "menuitemcheckbox", /Keep running/);
  await expect(item("api")).toContainText("Kept running");
  await choose("docs", "menuitem", /^Stop$/);
  await expect(item("docs")).toHaveAttribute("data-status", "stopped");
  await page.getByRole("button", { name: "Stop all" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Confirm" }).click();
  await expect(item("web")).toHaveAttribute("data-status", "stopped");
  await expect(page.getByRole("button", { name: "Stop all" })).toHaveCount(0);
  await choose("preview", "menuitem", /^Remove$/);
  await page.getByRole("alertdialog").getByRole("button", { name: "Confirm" }).click();
  await expect(item("preview")).toHaveCount(0);
  expect(await commands(page)).toEqual([
    ["project_server_set_keep_running", true], ["project_server_action", "stop"], ["project_server_stop_all", "api-server"], ["project_server_action", "remove"],
  ]);
  await done();
});

test("Korean and German fit on a phone", async ({ browser }) => {
  for (const locale of ["ko-KR", "de-DE"]) {
    const { page, done } = await open(browser, "light", 390, locale);
    await (await toServers(page)).click();
    const card = page.locator("[data-project-servers]");
    await expect(card.locator("[data-project-server]")).toHaveCount(5);
    await card.scrollIntoViewIfNeeded();
    expect(await card.evaluate((element) => element.scrollWidth - element.clientWidth)).toBeLessThanOrEqual(0);
    await shoot(page, "6-servers-390-" + locale);
    await done();
  }
});
