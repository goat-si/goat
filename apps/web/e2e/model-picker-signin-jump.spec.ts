// The model picker's sign-in strip (owner-approved 2026-12-22): one sentence and one button for a provider that needs a
// step, on this machine and on another one. The button opens Settings > Providers on the machine that needs it, with
// the provider open and its next action focused. GOAT2_SHOTS_DIR keeps the screenshots for the pull request.
import { expect, test, type Page } from "@playwright/test";

const SHOTS = process.env.GOAT2_SHOTS_DIR ?? "e2e/.results/shots";

interface Fake {
  received: Array<{ type?: string; machine?: { nodeId: string }; instanceId?: string }>;
}
const CLAUDE = "claudeAgent";

async function openNewThread(page: Page, scheme: "light" | "dark" = "light") {
  await page.addInitScript((mode) => window.localStorage.setItem("goat2:theme", mode), scheme);
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/?fake=machine-picker");
  await page.waitForFunction(() => "__goat2Fake" in window);
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" }).click({ timeout: 30_000 });
  await expect(page.locator("[data-new-thread-toolbar]").getByLabel("Run on")).toHaveText("This machine", { timeout: 30_000 });
}

/** Mac Studio serves its own provider list to Settings, as a host with remote settings does. */
async function serveStudioProviders(page: Page) {
  await page.evaluate(async () => {
    const path = "/src/host/fakeProviders.ts";
    const { demoProviderEntries } = (await import(/* @vite-ignore */ path)) as { demoProviderEntries(at: string): unknown[] };
    const fake = (window as unknown as { __goat2Fake: { serveFleetProviders(byNode: unknown): void } }).__goat2Fake;
    fake.serveFleetProviders({ "studio-node": demoProviderEntries("2026-12-22T00:00:00.000Z") });
  });
}

async function runOn(page: Page, nodeId: string) {
  await page.locator("[data-new-thread-toolbar]").getByLabel("Run on").click();
  await page.locator('[data-machine-row="' + nodeId + '"]').click();
}

async function openClaude(page: Page) {
  await page.getByRole("button", { name: /^New thread model:/ }).click();
  const picker = page.locator("[data-model-chip-popup]");
  await picker.locator('button[data-rail-provider="' + CLAUDE + '"]').click();
  await expect(picker.locator('[data-model-section="' + CLAUDE + '"]')).toBeVisible();
  return picker;
}

const received = (page: Page, type: string) =>
  page.evaluate((t) => (window as unknown as { __goat2Fake: Fake }).__goat2Fake.received.filter((f) => f.type === t), type);

const frame = (page: Page) => page.locator("[data-settings-scope-frame]");
const focused = (page: Page) => page.evaluate(() => document.activeElement?.textContent ?? "");

for (const scheme of ["light", "dark"] as const) {
  test("another machine: one sentence, one button, and the jump lands on its provider (" + scheme + ")", async ({ page }) => {
    await openNewThread(page, scheme);
    await serveStudioProviders(page);
    await runOn(page, "studio-node");
    const picker = await openClaude(page);
    const strip = picker.locator("[data-needs-you]");
    await expect(strip.locator("[data-needs-you-copy]")).toHaveText("Sign in to Claude on Mac Studio to use these models.");
    await expect(strip.getByRole("button")).toHaveText(["Sign in on Mac Studio"]);
    await expect(picker.locator('[data-model-section="' + CLAUDE + '"] [data-provider-login-badge]')).toHaveCount(0);
    const action = strip.getByRole("button");
    expect((await action.boundingBox())?.height).toBe(28);
    // Two lines of text at most, one 28 px button, the hairline under it: far below the 120 px the old panel took.
    expect((await strip.boundingBox())!.height).toBeLessThanOrEqual(80);
    // A disabled model row never leaves the picker.
    await expect(picker.locator("button[data-model-row]").first()).toBeDisabled();
    await page.mouse.move(5, 5);
    await picker.screenshot({ path: SHOTS + "/after-remote-" + scheme + ".png" });

    await action.click();
    await expect(frame(page)).toHaveAttribute("data-settings-scope-frame", "remote", { timeout: 30_000 });
    await expect(page.locator("[data-settings-scope-bar]")).toContainText("Mac Studio");
    await expect(page.locator('[data-provider-detail="' + CLAUDE + '"]')).toBeVisible();
    await expect(page.locator('[data-provider-row="' + CLAUDE + '"]')).toHaveAttribute("aria-current", "page");
    await expect(page.locator('[data-provider-detail="' + CLAUDE + '"] button[data-provider-primary]')).toBeFocused();
    expect(await focused(page)).toBe("Sign in");
    expect(await received(page, "provider_auth_start")).toEqual([]);
    await page.screenshot({ path: SHOTS + "/after-landing-remote-" + scheme + ".png" });

    // The page's own button then runs the sign-in on that machine.
    await page.keyboard.press("Enter");
    await expect.poll(() => received(page, "provider_auth_start")).toEqual([expect.objectContaining({ instanceId: CLAUDE, machine: { nodeId: "studio-node", name: "Mac Studio" } })]);
  });

  test("this machine: the same strip starts the sign-in and opens this machine (" + scheme + ")", async ({ page }) => {
    await openNewThread(page, scheme);
    await serveStudioProviders(page);
    const picker = await openClaude(page);
    const strip = picker.locator("[data-needs-you]");
    await expect(strip.locator("[data-needs-you-copy]")).toHaveText("Sign in to Claude to use these models.");
    await expect(strip.getByRole("button")).toHaveText(["Sign in"]);
    expect((await strip.boundingBox())!.height).toBeLessThanOrEqual(64);
    await page.mouse.move(5, 5);
    await picker.screenshot({ path: SHOTS + "/after-local-" + scheme + ".png" });
    await page.evaluate(() => { window.open = () => null; });
    await strip.getByRole("button").click();
    await expect.poll(() => received(page, "provider_auth_start")).toHaveLength(1);
    await expect(page.locator('[data-provider-detail="' + CLAUDE + '"]')).toBeVisible({ timeout: 30_000 });
    await expect(frame(page)).toHaveAttribute("data-settings-scope-frame", "local");
  });
}

test("a picker for this machine leaves the machine Settings showed last", async ({ page }) => {
  await openNewThread(page);
  await serveStudioProviders(page);
  await runOn(page, "studio-node");
  await (await openClaude(page)).locator("[data-needs-you-action]").click();
  await expect(frame(page)).toHaveAttribute("data-settings-scope-frame", "remote", { timeout: 30_000 });
  // Leaving Settings by its own button keeps the machine it showed; Back would restore the place from before the jump.
  await page.getByRole("button", { name: "Back to Threads" }).click();
  await page.locator("[data-new-thread-toolbar]").getByLabel("Run on").click();
  await page.locator('[data-machine-row="this-machine"]').click();
  await page.evaluate(() => { window.open = () => null; });
  await (await openClaude(page)).locator("[data-needs-you-action]").click();
  await expect(page.locator('[data-provider-detail="' + CLAUDE + '"]')).toBeVisible();
  await expect(frame(page)).toHaveAttribute("data-settings-scope-frame", "local");
});

test("a machine that went offline, and an older host here, say why and offer no button", async ({ page }) => {
  await openNewThread(page);
  await runOn(page, "studio-node");
  // The scene's host does not forward settings yet.
  let picker = await openClaude(page);
  await expect(picker.locator("[data-needs-you-copy]")).toHaveText("Update GOAT 2 on this machine to install or sign in to providers on Mac Studio from here.");
  await expect(picker.locator("[data-needs-you] button")).toHaveCount(0);
  await picker.screenshot({ path: SHOTS + "/after-older-host-light.png" });
  await serveStudioProviders(page);
  await expect(picker.locator("[data-needs-you-action]")).toHaveText("Sign in on Mac Studio");
  await page.evaluate(async () => {
    const path = "/src/host/demoFleetMachines.ts";
    const { demoFleetSnapshot } = (await import(/* @vite-ignore */ path)) as { demoFleetSnapshot(): { machines: Array<{ status: { machine: { nodeId: string }; state: string } }> } };
    const snapshot = demoFleetSnapshot();
    const fake = (window as unknown as { __goat2Fake: { showFleetSnapshot(s: unknown): void } }).__goat2Fake;
    fake.showFleetSnapshot({ ...snapshot, machines: snapshot.machines.map((m) => (m.status.machine.nodeId === "studio-node" ? { ...m, status: { ...m.status, state: "offline" } } : m)) });
  });
  picker = page.locator("[data-model-chip-popup]");
  await expect(picker.locator("[data-needs-you-copy]")).toHaveText("Mac Studio is offline. Reconnect it to sign in.");
  await expect(picker.locator("[data-needs-you] button")).toHaveCount(0);
  await picker.screenshot({ path: SHOTS + "/after-offline-light.png" });
});

test("a long machine name is cut in the button, before the arrow, and the sentence stays inside two lines", async ({ page }) => {
  await openNewThread(page);
  await serveStudioProviders(page);
  await page.evaluate(async () => {
    const path = "/src/host/demoFleetMachines.ts";
    const { demoFleetSnapshot } = (await import(/* @vite-ignore */ path)) as { demoFleetSnapshot(): { machines: Array<{ status: { machine: { nodeId: string; name: string } } }> } };
    const snapshot = demoFleetSnapshot();
    const fake = (window as unknown as { __goat2Fake: { showFleetSnapshot(s: unknown): void } }).__goat2Fake;
    fake.showFleetSnapshot({ ...snapshot, machines: snapshot.machines.map((m) => (m.status.machine.nodeId === "studio-node" ? { ...m, status: { ...m.status, machine: { nodeId: "studio-node", name: "디자인팀 공용 맥 스튜디오 (4층 회의실 옆, 렌더링 전용)" } } } : m)) });
  });
  await runOn(page, "studio-node");
  const picker = await openClaude(page);
  const strip = picker.locator("[data-needs-you]");
  const box = await strip.evaluate((el) => {
    const button = el.querySelector("button")!;
    const copy = el.querySelector<HTMLElement>("[data-needs-you-copy]")!;
    const arrow = button.querySelector("svg")!.getBoundingClientRect();
    const edge = button.getBoundingClientRect();
    return { inside: edge.right <= el.getBoundingClientRect().right, arrow: arrow.right <= edge.right && arrow.width === 12, height: edge.height, copy: copy.clientHeight };
  });
  expect(box).toMatchObject({ inside: true, arrow: true, height: 28 });
  expect(box.copy).toBeLessThanOrEqual(34);
  await picker.screenshot({ path: SHOTS + "/after-long-name-light.png" });
});
