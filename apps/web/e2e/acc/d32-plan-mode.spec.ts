import { expect, test, type Page } from "@playwright/test";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import {
  addProjectViaUi,
  composerTextbox,
  createGitProject,
  openThreadsMode,
  saveFailureArtifacts,
  selectModelAndEffort,
  sendComposerMessage,
  startRealHost,
  waitForRunToFinish,
  waitForTimelineText,
  type ManagedHost,
} from "./harness";

test.setTimeout(240_000);

const MODEL = /GPT-6\.1 Terra|gpt-6\.1-terra/i;
const modeBtn = (page: Page) => page.locator('button[aria-label*="mode. Click"]');

async function enterStandaloneSlash(page: Page, command: "/plan" | "/default") {
  const box = composerTextbox(page);
  await expect(box).toBeVisible({ timeout: 15_000 });
  await box.click();
  await box.fill(command);
  await page.keyboard.press("Enter");
}

function readThreadCardMode(host: ManagedHost, threadId: string): string | null {
  const cardPath = join(host.dataDir, "threads", threadId, "card.json");
  if (!existsSync(cardPath)) return null;
  const parsed = JSON.parse(readFileSync(cardPath, "utf8")) as {
    card?: { interactionMode?: string | null };
  };
  return parsed.card?.interactionMode ?? null;
}

test("D32 Codex plan mode toggle, /plan and /default, proposed plan card, new-thread defaults, and unsupported engine", async ({ page }) => {
  test.skip(!process.env.GOAT2_ACC_RUN_D32, "D32 runs against PM branch via GOAT2_ACC_RUN_D32=1");
  let host: ManagedHost | null = null;
  const observations: Record<string, unknown> = {};
  try {
    host = await startRealHost("D32");
    const project = createGitProject("D32");
    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);
    await selectModelAndEffort(page, MODEL, "low");

    // Step 1: Start a Codex thread without choosing a mode -> must be Default (never Plan).
    await expect(modeBtn(page)).toBeVisible({ timeout: 15_000 });
    await expect(modeBtn(page)).toContainText("Build");
    const runtimeMode = ((await page.getByLabel("Runtime mode", { exact: true }).innerText().catch(() => "")) || "").trim();
    observations.runtimeMode = runtimeMode;

    await sendComposerMessage(page, "Reply with exactly: ACC_D32_DEFAULT_INIT");
    await waitForTimelineText(page, "ACC_D32_DEFAULT_INIT", 90_000);
    await waitForRunToFinish(page);
    const defaultThreadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(defaultThreadId).toBeTruthy();
    await expect(modeBtn(page)).toContainText("Build");
    const omittedCardMode = readThreadCardMode(host, defaultThreadId!);
    observations.omittedCardMode = omittedCardMode;
    expect(omittedCardMode === null || omittedCardMode === "default").toBe(true);

    // Step 2: Switch to Plan with composer mode control, back to Build with control, then to Plan with /plan.
    await modeBtn(page).click();
    await expect(modeBtn(page)).toContainText("Plan", { timeout: 10_000 });
    await modeBtn(page).click();
    await expect(modeBtn(page)).toContainText("Build", { timeout: 10_000 });
    await enterStandaloneSlash(page, "/plan");
    await expect(modeBtn(page)).toContainText("Plan", { timeout: 10_000 });
    await expect(composerTextbox(page)).toHaveText("", { timeout: 5_000 });

    // Step 3: In Plan mode, ask to create d32_plan.txt containing PLAN -> expect proposed-plan card.
    const planFile = join(project, "d32_plan.txt");
    expect(existsSync(planFile)).toBe(false);
    await sendComposerMessage(page, "Create a file named d32_plan.txt containing PLAN");
    await waitForRunToFinish(page, 120_000);
    const proposedPlanRow = page.locator('[data-timeline] [data-timeline-row-kind="proposed-plan"]').last();
    await expect(proposedPlanRow).toBeVisible({ timeout: 30_000 });
    await expect(proposedPlanRow.getByRole("button", { name: "Plan actions" })).toBeVisible();

    const wroteInPlanMode = existsSync(planFile);
    observations.wroteInPlanMode = wroteInPlanMode;
    observations.planFileAfterPlanTurn = wroteInPlanMode ? readFileSync(planFile, "utf8").trim() : null;

    // Step 4: Switch back to Default via /default (and verify control toggle back and forth too), then create file.
    await enterStandaloneSlash(page, "/default");
    await expect(modeBtn(page)).toContainText("Build", { timeout: 10_000 });
    await expect(composerTextbox(page)).toHaveText("", { timeout: 5_000 });

    // Also prove switching via the mode control back to Plan and back to Build works.
    await modeBtn(page).click();
    await expect(modeBtn(page)).toContainText("Plan", { timeout: 10_000 });
    await modeBtn(page).click();
    await expect(modeBtn(page)).toContainText("Build", { timeout: 10_000 });

    await sendComposerMessage(page, "Create a file named d32_plan.txt containing PLAN");
    await waitForRunToFinish(page, 120_000);
    await expect
      .poll(() => (existsSync(planFile) ? readFileSync(planFile, "utf8").trim() : ""), { timeout: 30_000 })
      .toContain("PLAN");

    // Step 5: Start a NEW thread directly in Plan mode -> verify card interactionMode is "plan" and UI shows Plan.
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    await selectModelAndEffort(page, MODEL, "low");
    await expect(modeBtn(page)).toBeVisible({ timeout: 15_000 });
    await expect(modeBtn(page)).toContainText("Build");
    await modeBtn(page).click();
    await expect(modeBtn(page)).toContainText("Plan", { timeout: 10_000 });
    await sendComposerMessage(page, "Outline a 2-step plan to add a README badge.");
    await waitForRunToFinish(page, 120_000);
    const planThreadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(planThreadId).toBeTruthy();
    expect(planThreadId).not.toBe(defaultThreadId);
    await expect(modeBtn(page)).toContainText("Plan");
    await expect.poll(() => readThreadCardMode(host!, planThreadId!)).toBe("plan");
    await expect(page.locator('[data-timeline] [data-timeline-row-kind="proposed-plan"]').last()).toBeVisible({ timeout: 30_000 });

    // Step 6: Start another NEW thread WITHOUT choosing a mode -> must start in Default (never Plan).
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    await selectModelAndEffort(page, MODEL, "low");
    await expect(modeBtn(page)).toContainText("Build");
    await sendComposerMessage(page, "Reply with exactly: ACC_D32_SECOND_DEFAULT");
    await waitForTimelineText(page, "ACC_D32_SECOND_DEFAULT", 90_000);
    await waitForRunToFinish(page);
    const secondDefaultId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(secondDefaultId).toBeTruthy();
    await expect(modeBtn(page)).toContainText("Build");
    const secondDefaultMode = readThreadCardMode(host, secondDefaultId!);
    observations.secondDefaultMode = secondDefaultMode;
    expect(secondDefaultMode === null || secondDefaultMode === "default").toBe(true);

    // Step 7: Check if a non-plan-supporting engine is selectable in the model picker; if so, assert toggle absent.
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    const chip = page.locator("[data-model-chip]").first();
    await chip.locator("button").first().click();
    const panel = page.locator("[data-model-panel]");
    await expect(panel).toBeVisible({ timeout: 10_000 });
    const otherProviders = panel.locator('button[aria-label]:not([aria-label^="Codex"])');
    const otherCount = await otherProviders.count();
    let testedUnsupportedEngine: string | null = null;
    for (let i = 0; i < otherCount; i++) {
      const candidate = otherProviders.nth(i);
      const label = (await candidate.getAttribute("aria-label")) ?? "";
      if (!label || /Close|Search|Effort/i.test(label)) continue;
      await candidate.click().catch(() => {});
      const modelRow = panel.locator("button[data-model-row]").first();
      if (await modelRow.isVisible({ timeout: 2_000 }).catch(() => false)) {
        await modelRow.click();
        testedUnsupportedEngine = label;
        break;
      }
    }
    if (testedUnsupportedEngine) {
      await page.keyboard.press("Escape").catch(() => {});
      observations.unsupportedEngineChecked = testedUnsupportedEngine;
      await expect(modeBtn(page)).toHaveCount(0, { timeout: 10_000 });
    } else {
      await page.keyboard.press("Escape").catch(() => {});
      observations.unsupportedEngineChecked = "none-available-on-pen-cc-06";
    }

    console.log(`D32_OBSERVATIONS=${JSON.stringify(observations)}`);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D32", `${String(err)}\nobservations=${JSON.stringify(observations)}`);
    throw err;
  } finally {
    await host?.stop();
  }
});
