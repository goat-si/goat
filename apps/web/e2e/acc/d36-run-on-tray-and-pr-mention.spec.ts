import { expect, test, type Locator } from "@playwright/test";
import { execFileSync } from "node:child_process";
import {
  addProjectViaUi,
  composerTextbox,
  createGitProject,
  openThreadsMode,
  saveFailureArtifacts,
  startRealHost,
  type ManagedHost,
} from "./harness";

test.setTimeout(180_000);

async function boxOf(locator: Locator) {
  const b = await locator.boundingBox();
  if (!b) throw new Error("Expected element to have a bounding box");
  return b;
}

test("D36 new-thread Run on tray layout, details-panel zero-shift, and composer # PR mention with GitHub remote", async ({ page }) => {
  let host: ManagedHost | null = null;
  const diag: Record<string, unknown> = {};
  try {
    host = await startRealHost("D36");
    const project = createGitProject("D36");
    // Attach a GitHub remote so the # PR mention source activates cleanly.
    execFileSync("git", ["remote", "add", "origin", "https://github.com/example/demo-repo.git"], {
      cwd: project,
      stdio: "ignore",
    });

    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);

    const heading = page.locator("h1").first();
    const composerMain = page.locator('[data-slot="composer-shell"]').first();
    const toolbar = page.locator("[data-new-thread-toolbar]");
    const tray = toolbar.locator('[data-slot="composer-context-strip"]').first();
    const runOn = tray.locator('select[aria-label="Run on"]');
    const localBtn = tray.locator("[data-composer-context-control]").filter({ hasText: /Local|New worktree/ }).first();
    const branchBtn = tray.locator('[role="combobox"][aria-label^="Branch"]').first();

    await expect(heading).toBeVisible({ timeout: 15_000 });
    await expect(composerMain).toBeVisible({ timeout: 15_000 });
    await expect(tray).toBeVisible({ timeout: 15_000 });
    await expect(runOn).toBeVisible({ timeout: 15_000 });
    await expect(localBtn).toBeVisible({ timeout: 15_000 });
    await expect(branchBtn).toBeVisible({ timeout: 15_000 });

    // Verify only ONE visible context strip box (no nested/duplicate tray outline) and single-row alignment.
    const stripBoxes = await toolbar.locator('[data-slot="composer-context-strip"]').evaluateAll((els) =>
      els.map((el) => {
        const cs = getComputedStyle(el);
        const r = el.getBoundingClientRect();
        return { display: cs.display, width: Math.round(r.width), height: Math.round(r.height), top: Math.round(r.top) };
      }),
    );
    diag.withProjectStripBoxes = stripBoxes;
    const nonContentsStrips = stripBoxes.filter((s) => s.display !== "contents" && s.height > 0);
    expect(nonContentsStrips.length).toBe(1);

    const mainBox = await boxOf(composerMain);
    const trayBox = await boxOf(tray);
    const runOnBox = await boxOf(runOn);
    const localBox = await boxOf(localBtn);
    const branchBox = await boxOf(branchBtn);

    diag.withProjectBoxes = {
      mainBottom: Math.round(mainBox.y + mainBox.height),
      trayTop: Math.round(trayBox.y),
      trayBottom: Math.round(trayBox.y + trayBox.height),
      runOnY: Math.round(runOnBox.y),
      localY: Math.round(localBox.y),
      branchY: Math.round(branchBox.y),
    };

    // Tray sits directly attached under composer card (overlapping via -mt-4 seam, no separate gap).
    expect(trayBox.y).toBeLessThanOrEqual(mainBox.y + mainBox.height + 1);
    // Run on, Local, and Branch all sit on the same tray row inside tray bounds.
    expect(Math.abs(runOnBox.y - localBox.y)).toBeLessThanOrEqual(10);
    expect(Math.abs(branchBox.y - localBox.y)).toBeLessThanOrEqual(10);
    expect(runOnBox.y).toBeGreaterThanOrEqual(trayBox.y - 1);
    expect(runOnBox.y + runOnBox.height).toBeLessThanOrEqual(trayBox.y + trayBox.height + 2);

    // Check zero-shift of heading and composer card when toggling Thread details panel (project selected).
    const detailsToggle = page.getByRole("button", { name: "Toggle thread details panel" });
    await expect(detailsToggle).toBeVisible({ timeout: 10_000 });
    const hBefore = await boxOf(heading);
    const cBefore = await boxOf(composerMain);
    const tBefore = await boxOf(tray);

    await detailsToggle.click();
    await page.waitForTimeout(300);
    const hAfter = await boxOf(heading);
    const cAfter = await boxOf(composerMain);
    const tAfter = await boxOf(tray);

    diag.detailsToggleWithProject = {
      headingDx: Number((hAfter.x - hBefore.x).toFixed(2)),
      headingDy: Number((hAfter.y - hBefore.y).toFixed(2)),
      composerDx: Number((cAfter.x - cBefore.x).toFixed(2)),
      composerDy: Number((cAfter.y - cBefore.y).toFixed(2)),
      trayDx: Number((tAfter.x - tBefore.x).toFixed(2)),
      trayDy: Number((tAfter.y - tBefore.y).toFixed(2)),
    };
    expect(Math.abs(hAfter.x - hBefore.x)).toBeLessThanOrEqual(1.5);
    expect(Math.abs(hAfter.y - hBefore.y)).toBeLessThanOrEqual(1.5);
    expect(Math.abs(cAfter.x - cBefore.x)).toBeLessThanOrEqual(1.5);
    expect(Math.abs(cAfter.y - cBefore.y)).toBeLessThanOrEqual(1.5);
    expect(Math.abs(tAfter.x - tBefore.x)).toBeLessThanOrEqual(1.5);
    expect(Math.abs(tAfter.y - tBefore.y)).toBeLessThanOrEqual(1.5);

    // Toggle details panel back open and verify still stationary.
    await detailsToggle.click();
    await page.waitForTimeout(300);
    const hRestored = await boxOf(heading);
    const cRestored = await boxOf(composerMain);
    expect(Math.abs(hRestored.x - hBefore.x)).toBeLessThanOrEqual(1.5);
    expect(Math.abs(hRestored.y - hBefore.y)).toBeLessThanOrEqual(1.5);
    expect(Math.abs(cRestored.x - cBefore.x)).toBeLessThanOrEqual(1.5);
    expect(Math.abs(cRestored.y - cBefore.y)).toBeLessThanOrEqual(1.5);

    // Test # PR mention and @ file mention in composer with GitHub remote project.
    const box = composerTextbox(page);
    await expect(box).toBeVisible({ timeout: 10_000 });
    await box.click();
    await box.fill("#");
    const triggerMenu = page.locator('[role="listbox"], [data-composer-menu], [data-composer-trigger-menu]').first();
    await expect(triggerMenu).toBeVisible({ timeout: 10_000 });
    // Wait briefly for PR search to settle into results or honest empty/error state.
    await page.waitForTimeout(2_000);
    await expect(page.getByText("Something went wrong")).toHaveCount(0);
    const prMenuText = ((await triggerMenu.innerText().catch(() => "")) || "").trim();
    diag.hashPrMenuText = prMenuText.slice(0, 200);
    expect(prMenuText.length).toBeGreaterThan(0);

    // Verify @ file mention still works cleanly.
    await box.fill("@README");
    await expect(page.getByText("README.md").first()).toBeVisible({ timeout: 10_000 });
    await box.fill("");
    await page.keyboard.press("Escape").catch(() => {});

    // Switch to "or start without a project" and check Run on inside tray + no empty tray outline + details toggle zero-shift.
    const scratchBtn = page.getByRole("button", { name: /start without a project/i });
    await expect(scratchBtn).toBeVisible({ timeout: 10_000 });
    await scratchBtn.click();
    await expect(runOn).toBeVisible({ timeout: 10_000 });
    await expect(localBtn).toHaveCount(0);
    const scratchTrayText = ((await tray.innerText().catch(() => "")) || "").trim();
    const scratchTrayBox = await boxOf(tray);
    const scratchMainBox = await boxOf(composerMain);
    diag.scratchMode = {
      trayText: scratchTrayText,
      trayHeight: Math.round(scratchTrayBox.height),
      mainBottom: Math.round(scratchMainBox.y + scratchMainBox.height),
      trayTop: Math.round(scratchTrayBox.y),
    };
    expect(scratchTrayText).toContain("Run on");
    expect(scratchTrayBox.y).toBeLessThanOrEqual(scratchMainBox.y + scratchMainBox.height + 1);

    const hScratchBefore = await boxOf(heading);
    const cScratchBefore = await boxOf(composerMain);
    await detailsToggle.click();
    await page.waitForTimeout(300);
    const hScratchAfter = await boxOf(heading);
    const cScratchAfter = await boxOf(composerMain);
    diag.detailsToggleScratch = {
      headingDx: Number((hScratchAfter.x - hScratchBefore.x).toFixed(2)),
      headingDy: Number((hScratchAfter.y - hScratchBefore.y).toFixed(2)),
      composerDx: Number((cScratchAfter.x - cScratchBefore.x).toFixed(2)),
      composerDy: Number((cScratchAfter.y - cScratchBefore.y).toFixed(2)),
    };
    expect(Math.abs(hScratchAfter.x - hScratchBefore.x)).toBeLessThanOrEqual(1.5);
    expect(Math.abs(hScratchAfter.y - hScratchBefore.y)).toBeLessThanOrEqual(1.5);
    expect(Math.abs(cScratchAfter.x - cScratchBefore.x)).toBeLessThanOrEqual(1.5);
    expect(Math.abs(cScratchAfter.y - cScratchBefore.y)).toBeLessThanOrEqual(1.5);

    console.log(`D36_DIAG=${JSON.stringify(diag)}`);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D36", `${String(err)}\ndiag=${JSON.stringify(diag)}`);
    throw err;
  } finally {
    await host?.stop();
  }
});
