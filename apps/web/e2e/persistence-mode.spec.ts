import { expect, test, type Page } from "@playwright/test";
import type { FakeHost } from "../src/host/fakeHost.ts";

const threadId = "t-copy";
type DemoWindow = Window & typeof globalThis & { __goat2Fake: FakeHost };

function snapshot(page: Page) {
  return page.evaluate((id) => {
    const fake = (window as DemoWindow).__goat2Fake;
    const { card, lines } = fake.world.threads[id]!;
    return {
      active: card.activeRunId,
      paused: card.persistencePausedRunId,
      changes: fake.received.filter((f) => f.type === "change_thread"),
      controls: fake.received.filter((f) => f.type === "persistence_control"),
      stops: fake.received.filter((f) => f.type === "stop_thread"),
      inputs: lines.filter((l) => l.type === "input.accepted"),
      finishes: lines.filter((l) => l.type === "run.finished"),
    };
  }, threadId);
}

for (const theme of ["light", "dark"] as const) {
  test(`thread persistence pauses, resumes, stops and turns off (${theme})`, async ({ page }, testInfo) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
    await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41));
    await page.goto("/?fake=1NEM-1");
    await page.getByTestId("sidebar-settled-shelf-toggle").click();
    const row = page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid=sidebar-row-card]`);
    await row.click();
    await expect(page.locator(`[data-timeline="${threadId}"]`)).toBeVisible();
    await page.getByTestId("sidebar-settled-shelf-toggle").click();
    await page.getByRole("button", { name: "Toggle thread details panel", expanded: true }).click();
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    const composer = page.locator("[data-goat2-composer]");
    const toggle = composer.locator('[data-persistence-toggle="composer"]');
    const effort = composer.locator("[data-model-effort]");
    const layer = page.locator("[data-effort-layer]");
    const picker = layer.getByRole("button", { name: "Persistence mode", exact: true });
    const status = page.locator("[data-persistence-status]");
    const pause = status.getByRole("button", { name: "Pause", exact: true });
    const resume = status.getByRole("button", { name: "Resume", exact: true });
    const stop = status.getByRole("button", { name: "Stop", exact: true });
    const indicator = row.locator("[data-persistence-indicator]");
    const capture = async (state: string) => {
      await page.mouse.move(0, 0);
      await page.screenshot({ path: testInfo.outputPath(`persistence-${theme}-${state}.png`), animations: "disabled" });
    };

    // The same thread on an older catalog must not offer opt-in.
    await expect(effort).toBeVisible();
    await effort.click();
    await expect(layer).toBeVisible();
    await expect(picker).toHaveCount(0);
    await page.keyboard.press("Escape");
    await expect(toggle).toHaveCount(0);
    await capture("unsupported");
    await page.evaluate((id) => (window as DemoWindow).__goat2Fake.enablePersistenceScene(id), threadId);
    await expect(composer.locator("[data-model-chip-label]")).toHaveText("Demo");
    await expect(toggle).toHaveCount(0);
    await expect(status).toHaveCount(0);
    await effort.click();
    await expect(picker).toHaveAttribute("aria-pressed", "false");
    await expect(picker).toBeEnabled();
    await expect(layer.getByRole("slider")).toBeVisible();
    await capture("supported");
    await picker.click();
    await expect(picker).toHaveAttribute("aria-pressed", "true");
    await page.keyboard.press("Escape");
    await expect(toggle).toHaveAttribute("aria-pressed", "true");
    await expect(toggle).toBeEnabled();
    const message = composer.getByRole("textbox", { name: "Message", exact: true });
    await message.fill("Check the onboarding copy and suggest a clearer welcome message.");
    await message.press("Enter");
    await expect(pause).toBeEnabled();
    await expect(stop).toBeEnabled();
    await expect(status.getByRole("status")).toHaveText("Persistence mode · Running");
    // One banner, attached in the composer's banner dock (the Goal surface) and inside the composer's width.
    await expect(status).toHaveCount(1);
    await expect(composer.locator("[data-slot=composer-banner-attachment] [data-persistence-status]")).toBeVisible();
    const [banner, box] = await Promise.all([status.boundingBox(), composer.boundingBox()]);
    expect(banner!.x).toBeGreaterThanOrEqual(box!.x);
    expect(banner!.x + banner!.width).toBeLessThanOrEqual(box!.x + box!.width + 1);
    await expect(toggle).toBeDisabled();
    await expect(indicator).toBeVisible();
    await expect(indicator).toHaveAttribute("data-persistence-indicator", "on");
    await expect(row).toHaveAccessibleDescription("Persistence mode · On");
    const active = await snapshot(page);
    expect(active.active).toBeTruthy();
    expect(active.changes).toMatchObject([{ threadId, modelSelection: { options: expect.arrayContaining([
      { id: "reasoningEffort", value: "high" }, { id: "persistenceMode", value: true },
    ]) } }]);
    await capture("active");
    // A narrow pane keeps the mode, its state and both controls inside the composer.
    await page.setViewportSize({ width: 520, height: 900 });
    await expect(status.getByRole("status")).toHaveText("Persistence mode · Running");
    await expect(pause).toBeVisible();
    await expect(stop).toBeVisible();
    const [narrow, narrowBox] = await Promise.all([status.boundingBox(), composer.boundingBox()]);
    expect(narrow!.x).toBeGreaterThanOrEqual(narrowBox!.x);
    expect(narrow!.x + narrow!.width).toBeLessThanOrEqual(narrowBox!.x + narrowBox!.width + 1);
    await capture("active-narrow");
    await page.setViewportSize({ width: 1440, height: 900 });

    await pause.click();
    await expect(resume).toBeEnabled();
    await expect(status.getByRole("status")).toHaveText("Persistence mode · Paused");
    await expect(pause).toHaveCount(0);
    await expect(indicator).toHaveAttribute("data-persistence-indicator", "paused");
    await expect(row).toHaveAccessibleDescription("Persistence mode · Paused");
    const paused = await snapshot(page);
    expect(paused.active).toBeUndefined();
    expect(paused.paused).toBe(active.active);
    const pauseFrame = { threadId, action: "pause", expectedRunId: active.active };
    expect(paused.controls).toMatchObject([pauseFrame]);
    expect(paused.finishes).toMatchObject([{ runId: active.active, outcome: "interrupted", stoppedBy: "persistence_pause" }]);
    await capture("paused");

    await resume.click();
    await expect(pause).toBeEnabled();
    await expect(stop).toBeEnabled();
    await expect(indicator).toHaveAttribute("data-persistence-indicator", "on");
    const resumed = await snapshot(page);
    expect(resumed.controls).toMatchObject([pauseFrame, { threadId, action: "resume", expectedRunId: paused.paused }]);
    expect(resumed.paused).toBeUndefined();
    expect(resumed.active).toBeTruthy();
    expect(resumed.active).not.toBe(active.active);
    expect(resumed.inputs).toHaveLength(2);
    expect(resumed.inputs[1]?.text).toBe("Continue the paused task.");
    await expect(page.locator(`[data-timeline="${threadId}"]`)).toContainText("Continue the paused task.");
    expect(resumed.inputs[1]?.attachments).toBeUndefined();

    await stop.click();
    await expect(toggle).toBeEnabled();
    await expect(status.getByRole("status")).toHaveText("Persistence mode · Stopped");
    await expect(resume).toHaveCount(0);
    const stopped = await snapshot(page);
    expect(stopped.stops).toMatchObject([{ threadId }]);
    expect(stopped.active).toBeUndefined();
    expect(stopped.paused).toBeUndefined();
    await toggle.click();
    await expect(toggle).toHaveCount(0);
    await expect(effort).toBeEnabled();
    await expect(status).toHaveCount(0);
    await expect(row).toBeVisible();
    await expect(indicator).toHaveCount(0);
    const off = await snapshot(page);
    expect(off.changes).toHaveLength(2);
    expect(off.changes[1]).toMatchObject({ threadId, modelSelection: { options: expect.arrayContaining([
      { id: "reasoningEffort", value: "high" }, { id: "persistenceMode", value: false },
    ]) } });
    await capture("off");
    await effort.click();
    await expect(picker).toHaveAttribute("aria-pressed", "false");
    await picker.click();
    await expect(toggle).toHaveAttribute("aria-pressed", "true");
    await expect(picker).toHaveAttribute("aria-pressed", "true");
    await picker.click();
    await expect(picker).toHaveAttribute("aria-pressed", "false");
    await expect(toggle).toHaveCount(0);
    await expect(status).toHaveCount(0);
    await expect(effort).toContainText("High");
    await expect(picker).toBeEnabled();
    expect((await snapshot(page)).changes.slice(2)).toMatchObject([true, false].map((value) => ({
      threadId, modelSelection: { options: expect.arrayContaining([
        { id: "reasoningEffort", value: "high" }, { id: "persistenceMode", value },
      ]) },
    })));
  });
}

test("keyboard and palette update the focused thread without sending a message", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid=sidebar-row-card]`).click();
  await expect(page.locator(`[data-timeline="${threadId}"]`)).toBeVisible();
  await page.setViewportSize({ width: 768, height: 860 });
  await page.evaluate((id) => (window as DemoWindow).__goat2Fake.enablePersistenceScene(id), threadId);
  const toggle = page.locator('[data-persistence-toggle="composer"]');
  const effort = page.locator("[data-goat2-composer] [data-model-effort]");
  await expect(page.locator("[data-goat2-composer] [data-model-chip-label]")).toHaveText("Demo");
  await expect(toggle).toHaveCount(0);
  const before = await snapshot(page);
  const modifier = await page.evaluate(() => navigator.platform.includes("Mac") ? "Meta" : "Control");
  await effort.focus();
  await page.keyboard.press(`${modifier}+Alt+KeyP`);
  await expect(toggle).toHaveAttribute("aria-pressed", "true");
  await expect(toggle).toBeEnabled();
  await effort.focus();
  await page.keyboard.press(`${modifier}+k`);
  const palette = page.getByTestId("command-palette");
  await palette.getByRole("combobox").fill(">Persistence mode");
  await palette.getByRole("option", { name: /Persistence mode/i }).click();
  await expect(toggle).toHaveCount(0);
  await expect(effort).toBeEnabled();
  const after = await snapshot(page);
  expect(after.changes).toMatchObject([
    { threadId, modelSelection: { options: expect.arrayContaining([{ id: "persistenceMode", value: true }]) } },
    { threadId, modelSelection: { options: expect.arrayContaining([{ id: "persistenceMode", value: false }]) } },
  ]);
  expect(after.inputs).toEqual(before.inputs);
  await effort.focus();
  await page.keyboard.press(`${modifier}+k`);
  await palette.getByRole("combobox").fill(">Persistence mode");
  await palette.getByRole("option", { name: /Persistence mode/i }).click();
  await expect(toggle).toHaveAttribute("aria-pressed", "true");
  await expect(toggle).toBeEnabled();
  await effort.focus();
  await page.keyboard.press(`${modifier}+Alt+KeyP`);
  await expect(toggle).toHaveCount(0);
  expect((await snapshot(page)).inputs).toEqual(before.inputs);
});
