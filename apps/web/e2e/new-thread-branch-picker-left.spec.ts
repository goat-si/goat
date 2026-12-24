import { expect, test, type Page } from "@playwright/test";

// Owner report of 2026-12-11 ("이 중간 브랜치 ui는 도대체 무엇인가???"): in a wide New chat composer the branch picker
// floated in the middle of the footer strip. BranchToolbar's Local group grew (flex-1) and the Open terminal ghost's host
// grew too (mux.css, flex: 1), so the two split the free space and the branch sat between them. The branch belongs beside
// [This machine] / [Local]; only the terminal ghost sits at the right end. GOAT2_SHOTS_DIR keeps the screenshots.
const SHOTS = process.env.GOAT2_SHOTS_DIR ?? "e2e/.results/shots";

async function openNewThread(page: Page, width: number) {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/?fake=machine-picker");
  await page.waitForFunction(() => Boolean((window as unknown as { __goat2Fake?: unknown }).__goat2Fake));
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" }).click();
  await expect(page.locator("[data-new-thread-toolbar]").getByLabel("Run on")).toHaveText("This machine");
  await page.setViewportSize({ width, height: 800 });
}

async function footerRects(page: Page, workspaceText: RegExp) {
  const toolbar = page.locator("[data-new-thread-toolbar]");
  const strip = await toolbar.locator("[data-slot=composer-context-strip]").first().boundingBox();
  const machine = await toolbar.getByLabel("Run on").boundingBox();
  const workspace = await toolbar.locator("[data-composer-context-control]:visible").filter({ hasText: workspaceText }).first().boundingBox();
  const branch = await toolbar.getByRole("combobox", { name: /^Branch:/ }).boundingBox();
  const terminal = await toolbar.locator("[data-composer-open-terminal]").boundingBox();
  if (!strip || !machine || !workspace || !branch || !terminal) throw new Error("footer control missing");
  return { strip, machine, workspace, branch, terminal };
}

type Rects = Awaited<ReturnType<typeof footerRects>>;
function expectBranchBesideWorkspace(r: Rects) {
  const info = JSON.stringify(r);
  // One row: machine, workspace and branch packed at the left, a gap of at most one gap-1 plus padding between them.
  expect(Math.abs(r.branch.y - r.workspace.y), info).toBeLessThan(4);
  expect(r.workspace.x - (r.machine.x + r.machine.width), info).toBeGreaterThanOrEqual(0);
  expect(r.workspace.x - (r.machine.x + r.machine.width), info).toBeLessThan(16);
  expect(r.branch.x - (r.workspace.x + r.workspace.width), info).toBeGreaterThanOrEqual(0);
  expect(r.branch.x - (r.workspace.x + r.workspace.width), info).toBeLessThan(16);
  // The terminal ghost owns the right end; the free space sits between the branch and it.
  expect(r.strip.x + r.strip.width - (r.terminal.x + r.terminal.width), info).toBeGreaterThanOrEqual(0);
  expect(r.strip.x + r.strip.width - (r.terminal.x + r.terminal.width), info).toBeLessThan(20);
  expect(r.terminal.x - (r.branch.x + r.branch.width), info).toBeGreaterThan(40);
}

for (const width of [1280, 640]) {
  test(`the branch picker sits beside This machine and Local, the terminal ghost at the right end (${width}px)`, async ({ page }) => {
    await openNewThread(page, width);
    await expect(page.locator("[data-new-thread-toolbar]").getByRole("combobox", { name: /^Branch:/ })).toBeVisible();
    await page.locator("[data-new-thread-toolbar]").screenshot({ path: SHOTS + `/new-thread-footer-${width}.png` });
    expectBranchBesideWorkspace(await footerRects(page, /Local/));
  });
}

test("a local New worktree draft keeps the branch picker beside the workspace control", async ({ page }) => {
  await openNewThread(page, 1280);
  const toolbar = page.locator("[data-new-thread-toolbar]");
  await toolbar.locator('[data-composer-shortcut="composer.workspace"]').click();
  await page.getByRole("menuitemradio", { name: "New worktree" }).click();
  await expect(toolbar.getByRole("combobox", { name: /^Branch:/ })).toBeVisible();
  await toolbar.screenshot({ path: SHOTS + "/new-thread-footer-local-worktree.png" });
  expectBranchBesideWorkspace(await footerRects(page, /worktree/i));
});

test("a remote machine's New worktree draft keeps the branch picker beside the workspace control", async ({ page }) => {
  await openNewThread(page, 1280);
  const toolbar = page.locator("[data-new-thread-toolbar]");
  await toolbar.getByLabel("Run on").click();
  await page.locator('[data-machine-row="studio-node"]').click();
  await expect(toolbar.getByLabel("Run on")).toHaveText("Mac Studio");
  await toolbar.locator('[data-composer-shortcut="composer.workspace"]').click();
  await page.getByRole("menuitemradio", { name: "New worktree" }).click();
  await expect(toolbar.getByRole("combobox", { name: /^Branch:/ })).toBeVisible();
  await toolbar.screenshot({ path: SHOTS + "/new-thread-footer-remote-worktree.png" });
  expectBranchBesideWorkspace(await footerRects(page, /worktree/i));
});
