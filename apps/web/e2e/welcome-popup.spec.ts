import { expect, test, type Page } from "@playwright/test";
import { mkdir } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";

type FixtureWindow = Window & { __goat2FakeHost: { received: Array<{ type: string; instanceId?: string; defaultModelSelection?: unknown }> }; __welcomeCommands: string[] };

const shots = join(homedir(), ".cache/goat2/shots/goat2_onboarding_popup");
async function capture(page: Page, name: string) {
  await mkdir(shots, { recursive: true });
  await page.screenshot({ path: join(shots, `${name}.png`) });
}
async function identity(page: Page, screenshot = true) {
  await page.getByRole("button", { name: "Use without an account" }).click();
  await expect(page.locator('[data-onboarding-step="j0"]')).toBeVisible();
  if (screenshot) await capture(page, "O2-identity");
  await page.locator('[data-onboarding-step="j0"]').getByRole("button", { name: "Continue" }).click();
  await expect(page.locator('[data-welcome-step="machines"]')).toBeVisible();
}

test("explains why a display name over 64 characters cannot continue", async ({ page }) => {
  await page.goto("/e2e/support/welcome/");
  await page.getByRole("button", { name: "Use without an account" }).click();
  const identity = page.locator('[data-onboarding-step="j0"]');
  const owner = identity.locator("[data-identity-owner]");
  const continueButton = identity.getByRole("button", { name: "Continue" });
  await identity.locator("[data-identity-machine]").fill("qa-desktop");

  await owner.fill("a".repeat(65));
  await expect(owner).toHaveAccessibleDescription("Use 64 characters or fewer.");
  await expect(continueButton).toBeDisabled();
  await capture(page, "display-name-too-long");

  await owner.fill("🦊".repeat(64));
  await expect(owner).not.toHaveAttribute("aria-invalid");
  await expect(owner).not.toHaveAccessibleDescription("Use 64 characters or fewer.");
  await expect(continueButton).toBeEnabled();
});

test("fresh welcome persists selection and reaches the actual composer", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/e2e/support/welcome/");
  await expect(page.locator('[data-welcome-step="greeting"]')).toBeVisible();
  await capture(page, "O1-greeting");
  await identity(page);
  await expect.poll(() => page.evaluate(() => JSON.parse(sessionStorage.getItem("welcome-test-settings") ?? "{}"))).toMatchObject({ onboardingStartedAt: expect.any(String) });
  await capture(page, "O3-machines");
  await page.getByRole("button", { name: "Add a machine" }).click();
  await expect(page.getByRole("dialog", { name: "Add a machine" })).toBeVisible();
  await page.getByRole("dialog", { name: "Add a machine" }).getByRole("button", { name: "Cancel" }).click();
  await expect(page.locator('[data-welcome-step="machines"]')).toBeVisible();
  await page.getByRole("button", { name: "Just this computer" }).click();
  const providers = page.getByRole("region", { name: "Connect your agents" });
  await expect(providers.getByText("Not installed")).toBeVisible();
  await expect(providers.getByText("Sign in needed")).toBeVisible();
  await expect(providers.getByText("Connected").first()).toBeVisible();
  await expect(providers.locator("li").getByText("OpenCode", { exact: true })).toBeVisible();
  const missingAgent = providers.locator("li").filter({ hasText: "Antigravity" });
  await expect(missingAgent.getByText("Not installed")).toBeVisible();
  const installLink = missingAgent.getByRole("link", { name: "Install", exact: true });
  await expect(installLink).toBeVisible();
  await expect(installLink).toHaveAttribute("href", "https://antigravity.google/docs/getting-started?tab=cli");
  await capture(page, "O5-providers");
  await capture(page, "O5-install");
  for (const [agent, action, shot] of [["Claude", "Connect", "O5-auth"], ["OpenCode", "Set up", "O5-extra-setup"]]) {
    await providers.locator("li").filter({ hasText: agent }).getByRole("button", { name: action }).click();
    if (action !== "Set up") {
      const expected = { type: "provider_auth_start", instanceId: "claudeAgent" };
      await expect.poll(() => page.evaluate(() => (window as FixtureWindow).__goat2FakeHost.received)).toContainEqual(expect.objectContaining(expected));
    }
    await expect(providers.getByRole("button", { name: "Close setup" })).toBeVisible();
    const detail = providers.locator(".welcome-provider-detail");
    const instanceId = action === "Connect" ? "claudeAgent" : "opencode";
    await expect(detail.locator(`[data-provider-detail="${instanceId}"]`)).toBeVisible();
    await expect(providers.locator(".welcome-provider-list")).toHaveCount(0);
    await expect(providers.getByLabel("Agent")).toHaveCount(0);
    await expect(page.locator(".welcome-goat")).toBeVisible();
    if (action === "Connect") await expect(detail.getByText("Finish signing in in your browser.")).toBeVisible();
    await capture(page, shot);
    await providers.getByRole("button", { name: "Close setup" }).click();
    await expect(providers.locator(".welcome-provider-list")).toBeVisible();
    if (action !== "Set up") {
      const type = "provider_auth_start";
      await providers.locator("li").filter({ hasText: agent }).getByRole("button", { name: "Set up" }).click();
      await expect(providers.locator(`[data-provider-detail="${instanceId}"]`)).toBeVisible();
      expect(await page.evaluate((command) => (window as FixtureWindow).__goat2FakeHost.received.filter((f) => f.type === command).length, type)).toBe(1);
      await providers.getByRole("button", { name: "Close setup" }).click();
    }
  }
  await providers.getByLabel("Agent").selectOption("codex");
  await providers.getByLabel("Model").selectOption("gpt-6.1-terra");
  await capture(page, "O5-selection");
  await providers.getByRole("button", { name: "Use as default and continue" }).click();
  const prefs = page.locator("[data-welcome-preferences]");
  await expect(prefs.getByLabel("Share memory across devices")).toBeVisible();
  await capture(page, "O6-preferences");
  await prefs.getByLabel("Share memory across devices").check();
  await prefs.getByRole("button", { name: "Continue" }).click();
  await expect(page.locator('[data-welcome-step="ready"]')).toBeVisible();
  await capture(page, "O7-ready");
  await page.getByRole("button", { name: "Go to Bot Home" }).click();
  await expect(page.getByRole("dialog", { name: "Welcome to GOAT" })).toHaveCount(0);
  await expect.poll(() => page.evaluate(() => JSON.parse(sessionStorage.getItem("welcome-test-settings") ?? "{}"))).toMatchObject({ defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-terra" }, onboardingCompletedAt: expect.any(String) });
  await expect(page.getByRole("textbox", { name: "Message GOAT" })).toBeVisible();
  await capture(page, "O7-bot-home");
  const received = (type: string) => page.evaluate((t) => (window as FixtureWindow).__goat2FakeHost.received.filter((f) => f.type === t), type);
  // Reading the saved O5 preference never applies it: the first send asks first.
  expect(await received("update_bot")).toHaveLength(0);
  const composer = page.getByRole("textbox", { name: "Message GOAT" });
  await composer.fill("Hello GOAT");
  await composer.press("Enter");
  const confirm = page.getByRole("alert").filter({ hasText: "for this conversation?" });
  await expect(confirm).toContainText("codex · gpt-6.1-terra");
  await capture(page, "first-send-confirm");
  expect(await received("update_bot")).toHaveLength(0);
  expect(await received("send_input")).toHaveLength(0);
  await confirm.getByRole("button", { name: "Use model" }).click();
  await expect.poll(async () => (await received("update_bot")).map((f) => f.defaultModelSelection)).toEqual([{ instanceId: "codex", model: "gpt-6.1-terra" }]);
  await expect.poll(async () => (await received("send_input")).length).toBe(1);
  await expect(confirm).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^GOAT model: (gpt-6\.1-terra|6\.1 Terra)$/ })).toBeVisible();
  await capture(page, "composer");
  await page.reload();
  await expect(page.getByRole("dialog", { name: "Welcome to GOAT" })).toHaveCount(0);
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Show welcome again" }).click();
  await expect(page.getByRole("region", { name: "Connect your agents" })).toBeVisible();
  await page.getByRole("button", { name: "Skip for now" }).click();
  await page.locator("[data-welcome-preferences]").getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("dialog", { name: "Welcome to GOAT" })).toHaveCount(0);
});

test("skipping agent selection keeps the first draft unsent", async ({ page }) => {
  await page.goto("/e2e/support/welcome/");
  await identity(page, false);
  await page.getByRole("button", { name: "Just this computer" }).click();
  await page.getByRole("button", { name: "Skip for now" }).click();
  await page.locator("[data-welcome-preferences]").getByRole("button", { name: "Continue" }).click();
  await page.getByRole("button", { name: "Go to Bot Home" }).click();
  await expect(page.getByRole("button", { name: /GOAT model: Choose a model/ })).toBeVisible();
  const composer = page.getByRole("textbox", { name: "Message GOAT" });
  await composer.fill("First draft for the bot");
  await composer.press("Enter");
  await expect(composer).toContainText("First draft for the bot");
  expect(await page.evaluate(() => (window as FixtureWindow).__goat2FakeHost.received.filter((f) => f.type === "send_input"))).toHaveLength(0);
  expect(await page.evaluate(() => JSON.parse(sessionStorage.getItem("welcome-test-settings") ?? "{}"))).not.toHaveProperty("defaultModelSelection");
});

test("legacy confirmed identity does not reopen welcome without a completion timestamp", async ({ page }) => {
  await page.goto("/e2e/support/welcome/?legacy=1");
  await expect(page.getByRole("textbox", { name: "Message GOAT" })).toBeVisible();
  await expect(page.getByRole("dialog", { name: "Welcome to GOAT" })).toHaveCount(0);
  expect(await page.evaluate(() => JSON.parse(sessionStorage.getItem("welcome-test-settings") ?? "{}"))).not.toHaveProperty("onboardingCompletedAt");
});

for (const dismissal of ["close", "escape"] as const) {
  test(`old Pen can dismiss a rejected identity save with ${dismissal}`, async ({ page }) => {
    await page.goto("/e2e/support/welcome/?old-pen=1");
    const identity = page.locator('[data-onboarding-step="j0"]');
    await expect(identity).toBeVisible();
    await identity.locator("[data-identity-owner]").fill("Another name");
    await identity.getByRole("button", { name: "Continue" }).click();
    await expect(identity.getByRole("alert")).toHaveText("This machine's Pen is too old to keep an owner name. Update GOAT and try again.");
    if (dismissal === "close") {
      await expect(identity.getByRole("button", { name: "Close", exact: true })).toBeVisible();
      await capture(page, "stale-Pen-with-close");
      await identity.getByRole("button", { name: "Close", exact: true }).click();
    } else await page.keyboard.press("Escape");
    await expect(identity).toHaveCount(0);
    const composer = page.getByRole("textbox", { name: "Message GOAT" });
    await composer.fill("Draft remains available");
    await expect(composer).toContainText("Draft remains available");
    await expect(identity).toHaveCount(0);
    expect(await page.evaluate(() => (window as FixtureWindow).__welcomeCommands)).not.toContain("client_settings_update");
  });
}

test("new host with old Pen permits dismissal without completing welcome", async ({ page }) => {
  await page.goto("/e2e/support/welcome/?old-pen=1&new-settings=1");
  await page.getByRole("button", { name: "Use without an account" }).click();
  const identity = page.locator('[data-onboarding-step="j0"]');
  await identity.locator("[data-identity-owner]").fill("Another name");
  await identity.getByRole("button", { name: "Continue" }).click();
  await expect(identity.getByRole("alert")).toHaveText("This machine's Pen is too old to keep an owner name. Update GOAT and try again.");
  await page.getByRole("dialog", { name: "Welcome to GOAT" }).getByRole("button", { name: "Close", exact: true }).click();
  const composer = page.getByRole("textbox", { name: "Message GOAT" });
  await composer.fill("Draft remains available");
  await expect(composer).toContainText("Draft remains available");
  await expect(page.getByRole("dialog", { name: "Welcome to GOAT" })).toHaveCount(0);
  const settings = await page.evaluate(() => JSON.parse(sessionStorage.getItem("welcome-test-settings") ?? "{}"));
  expect(settings).toMatchObject({ onboardingStartedAt: expect.any(String) });
  expect(settings).not.toHaveProperty("onboardingCompletedAt");
});

test("closing greeting before starting writes no settings", async ({ page }) => {
  await page.goto("/e2e/support/welcome/");
  const dialog = page.getByRole("dialog", { name: "Welcome to GOAT" });
  await expect(page.locator('[data-welcome-step="greeting"]')).toBeVisible();
  await dialog.getByRole("button", { name: "Close", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  expect(await page.evaluate(() => (window as FixtureWindow).__welcomeCommands)).not.toContain("client_settings_update");
});

test("Tailscale off in a narrow viewport", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/e2e/support/welcome/?offline=1");
  await identity(page, false);
  await expect(page.getByText(/Turn on Tailscale/)).toBeVisible();
  await capture(page, "O3b-tailscale-off-narrow");
  const bubble = await page.locator(".welcome-bubble").boundingBox();
  const text = await page.getByText(/Turn on Tailscale/).boundingBox();
  expect(bubble && text && bubble.y + bubble.height <= text.y).toBe(true);
});

test("welcome fits a 320px viewport with a long machine name", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 844 });
  await page.goto("/e2e/support/welcome/");
  await page.getByRole("button", { name: "Use without an account" }).click();
  await page.locator("[data-identity-machine]").fill("very-long-test-machine-name-1234");
  await capture(page, "O2-identity-320");
  await page.locator('[data-onboarding-step="j0"]').getByRole("button", { name: "Continue" }).click();
  await expect(page.locator('[data-welcome-step="machines"]')).toBeVisible();
  const label = await page.locator(".welcome-machine").boundingBox();
  const bot = await page.locator(".welcome-goat").boundingBox();
  expect(label && bot && (label.x + label.width <= bot.x || bot.x + bot.width <= label.x || label.y + label.height <= bot.y || bot.y + bot.height <= label.y)).toBe(true);
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await capture(page, "O3-machines-320");
});

// #5616: keyboard-only onboarding. Enter on the identity step's Continue unmounted the focused button, focus left the
// modal and the background composer could take it while the welcome dialog was still open.
test("keyboard Continue on the identity step keeps focus inside the welcome dialog", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/e2e/support/welcome/");
  await expect(page.locator('[data-welcome-step="greeting"]')).toBeVisible();
  await page.getByRole("button", { name: "Use without an account" }).focus();
  await page.keyboard.press("Enter");
  const next = page.locator('[data-onboarding-step="j0"]').getByRole("button", { name: "Continue" });
  await expect(next).toBeVisible();
  await next.focus();
  await page.keyboard.press("Enter");
  await expect(page.locator('[data-welcome-step="machines"]')).toBeVisible();
  const focusInDialog = () => page.evaluate(() => document.activeElement?.closest('[role="dialog"][aria-label="Welcome to GOAT"]') != null);
  await page.keyboard.press("Tab");
  await capture(page, "5616-keyboard-after-continue");
  expect(await focusInDialog(), "Tab after Continue left the welcome dialog").toBe(true);
  for (let i = 0; i < 12; i++) {
    await page.keyboard.press(i % 3 === 2 ? "Shift+Tab" : "Tab");
    expect(await focusInDialog(), `keystroke ${i + 1} left the welcome dialog`).toBe(true);
  }
});
