import { expect, test, type Page } from "@playwright/test";
import type { FakeHost } from "../src/host/fakeHost.ts";

// P3-T project script terminals (PRD part3/sidebar.md "스크립트 실행 터미널": a project script opens in a new drawer tab).
// v1 ProjectScriptsControl runs a script in a new drawer terminal and types its command there (useChatTerminalActions
// runProjectScript); a project without scripts offers "Add action", whose save the host cannot take yet (lane P5-P).

interface TerminalTestWindow extends Window {
  __goat2Fake?: Pick<FakeHost, "received" | "send" | "terminals">;
  __terminalPaints?: string[];
}

type Owner = "drawer" | "right-panel";
const input = 'textarea[aria-label="Terminal input"]';
const inputsOf = (page: Page, owner: Owner) => page.locator(`[data-terminal-owner="${owner}"]:visible ${input}`);
const painted = (page: Page, owner: Owner, text: string) => page.evaluate(([who, value]) =>
  Boolean((window as TerminalTestWindow).__terminalPaints?.some((line) => line.startsWith(`${who}:`) && line.includes(value!))), [owner, text]);
const opens = (page: Page) => page.evaluate(() => (window as TerminalTestWindow).__goat2Fake!.received
  .flatMap((frame) => (frame.type === "terminal_open" ? [{ threadId: frame.threadId, cwd: frame.cwd, cols: frame.cols, rows: frame.rows }] : [])));
const scripts = (page: Page) => page.locator("[data-project-scripts]");

async function openScene(page: Page, scene: string) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(() => {
    const paints: string[] = [];
    (window as TerminalTestWindow).__terminalPaints = paints;
    const fill = CanvasRenderingContext2D.prototype.fillText;
    CanvasRenderingContext2D.prototype.fillText = function (text, x, y, maxWidth) {
      const owner = this.canvas.closest<HTMLElement>("[data-terminal-owner]")?.dataset.terminalOwner;
      if (owner) {
        if (paints.length >= 2048) paints.shift();
        paints.push(`${owner}:${text}`);
      }
      if (maxWidth === undefined) fill.call(this, text, x, y);
      else fill.call(this, text, x, y, maxWidth);
    };
  });
  await page.goto(`/?fake=${scene}`);
}

test("a project script runs in a new drawer tab per run, remembers the last one and moves like any terminal", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await openScene(page, "project-scripts");

  // The drawer is closed; the control offers the project's first regular script (v1 primaryProjectScript).
  const run = scripts(page).getByRole("button", { name: "Run Dev server" });
  await expect(run).toBeVisible();
  await expect(inputsOf(page, "drawer")).toHaveCount(0);

  // 1. Run: one terminal_open in the thread's folder at v1's script grid, the drawer opens on it, the command is typed.
  await run.click();
  await expect(inputsOf(page, "drawer")).toHaveCount(1);
  await expect(page.locator("[data-terminal-drawer-toggle]")).toHaveAttribute("aria-pressed", "true");
  await expect.poll(() => painted(page, "drawer", "pnpm dev")).toBe(true);
  expect(await opens(page)).toEqual([{ threadId: "t-copy", cwd: "~/Developer/web-dashboard", cols: 120, rows: 30 }]);

  // 2. The script menu runs another script in another new drawer terminal (one session per run).
  await scripts(page).getByRole("button", { name: "Script actions" }).click();
  await page.getByRole("menuitem", { name: "Test" }).click();
  await expect.poll(async () => (await opens(page)).length).toBe(2);
  const drawer = page.locator('[data-terminal-owner="drawer"]:visible');
  await expect(drawer.getByRole("button", { name: /^Close Demo Terminal/ })).toHaveCount(2);
  await expect.poll(() => painted(page, "drawer", "pnpm test")).toBe(true);
  const typed = await page.evaluate(() => (window as TerminalTestWindow).__goat2Fake!.received
    .filter((frame) => frame.type === "terminal_input").map((frame) => ("terminalId" in frame ? frame.terminalId : "")));
  const ids = await page.evaluate(() => (window as TerminalTestWindow).__goat2Fake!.terminals.list("t-copy").map((t) => t.terminalId));
  expect(ids).toHaveLength(2);
  expect(typed).toEqual(ids);

  // 3. The primary button follows the last run script (v1 lastInvokedScriptByProjectId).
  await expect(scripts(page).getByRole("button", { name: "Run Test" })).toBeVisible();

  // 4. A script terminal is a drawer terminal: it moves to a right-panel tab on the same session (no new open).
  await page.getByRole("button", { name: "Move terminal to right panel" }).click();
  await expect(inputsOf(page, "right-panel")).toHaveCount(1);
  await expect(inputsOf(page, "drawer")).toHaveCount(1);
  await expect.poll(() => painted(page, "right-panel", "pnpm test")).toBe(true);
  expect(await opens(page)).toHaveLength(2);
  expect(errors).toEqual([]);
});

test("a project without scripts offers Add action; saving shows that this connection cannot change project actions", async ({ page }) => {
  await openScene(page, "project-scripts");
  // api-server's thread: the project the host serves without scripts.
  await page.locator('[data-sidebar-row="goat2-local:t-mem"][data-testid=sidebar-row-card]').click();
  const add = scripts(page).getByRole("button", { name: "Add action" });
  await expect(add).toBeVisible();
  await add.click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name").fill("Lint");
  await dialog.getByLabel("Command").fill("pnpm lint");
  await dialog.getByRole("button", { name: "Save action" }).click();
  await expect(dialog.getByText("This connection cannot change project actions.")).toBeVisible();
  expect(await opens(page)).toEqual([]);
});

test("while the host refuses projects the control shows v1's no-scripts state and a save shows the host's reason", async ({ page }) => {
  await openScene(page, "project-scripts-refused");
  await expect(scripts(page).getByRole("button", { name: /^Run / })).toHaveCount(0);
  const add = scripts(page).getByRole("button", { name: "Add action" });
  await expect(add).toBeVisible();
  await add.click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name").fill("Dev");
  await dialog.getByLabel("Command").fill("pnpm dev");
  await dialog.getByRole("button", { name: "Save action" }).click();
  await expect(dialog.getByText("this feed is not available yet")).toBeVisible();
  expect(await opens(page)).toEqual([]);
});

test("demo scenes without served projects draw no scripts control", async ({ page }) => {
  await openScene(page, "1NEM-1");
  await expect(page.locator("[data-thread-terminal-drawer]")).toHaveCount(0);
  await expect(scripts(page).getByRole("button")).toHaveCount(0);
});
