import { expect, test, type Browser } from "@playwright/test";
import path from "node:path";
import { lowContrastText } from "./testing/contrast.ts";

// The first run's provider step in every state that is not simply ready or missing, and the Hub offer on a computer that
// joined others (issue #7089). GOAT2_SHOT_DIR keeps the screenshots.
const shotDir = process.env.GOAT2_SHOT_DIR;
const HOST = "http://127.0.0.1:41998";

async function open(browser: Browser, scheme: "light" | "dark", query: string, width = 1280) {
  const context = await browser.newContext({ locale: "en-US", colorScheme: scheme, viewport: { width, height: 940 }, deviceScaleFactor: 2 });
  const page = await context.newPage();
  const errors: string[] = [];
  page.on("pageerror", (err) => errors.push(err.message));
  await page.goto("/e2e/support/welcome/?" + query);
  await page.getByRole("button", { name: "Use without an account" }).click();
  await page.locator('[data-onboarding-step="j0"]').getByRole("button", { name: "Continue" }).click();
  await expect(page.locator('[data-welcome-step="machines"]')).toBeVisible();
  const shoot = async (name: string, part: string) => {
    const box = page.locator(part).first();
    await expect(box).toBeVisible();
    expect(await box.evaluate((el) => el.scrollWidth - el.clientWidth), name + " overflows sideways").toBeLessThanOrEqual(1);
    expect(await lowContrastText(page, part, part), name).toEqual([]);
    if (shotDir) await page.screenshot({ path: path.join(shotDir, name + "-" + scheme + ".png"), animations: "disabled" });
  };
  const toProviders = async () => {
    await page.getByRole("button", { name: "Just this computer" }).click();
    const step = (driver: string) => page.locator('[data-welcome-provider-driver="' + driver + '"]');
    await expect(step("codex")).toBeVisible();
    return step;
  };
  return { page, shoot, toProviders, done: async () => { expect(errors).toEqual([]); await context.close(); } };
}

for (const scheme of ["light", "dark"] as const) {
  test("a provider that cannot confirm its sign-in is usable, and an off one turns on " + scheme, async ({ browser }) => {
    const { page, shoot, toProviders, done } = await open(browser, scheme, "providers=unconfirmed");
    const row = await toProviders();
    await expect(row("codex")).toHaveAttribute("data-welcome-step", "ready_unverified");
    await expect(row("claudeAgent")).toHaveAttribute("data-welcome-step", "turn_on");
    await expect(row("antigravity")).toHaveAttribute("data-welcome-step", "sign_in_check");
    await expect(page.getByRole("combobox", { name: "Agent" })).toHaveValue("codex");
    await expect(page.getByRole("button", { name: "Use as default and continue" })).toBeEnabled();
    await shoot("5a-providers-unconfirmed", ".welcome-providers");
    await row("claudeAgent").getByRole("button", { name: "Turn on" }).click();
    await expect.poll(() => page.evaluate(() => (window as unknown as { __welcomeCommands: string[] }).__welcomeCommands)).toContain("set_provider_instance");
    await expect(row("claudeAgent")).not.toHaveAttribute("data-welcome-step", "turn_on");
    await done();
  });

  test("broken, manual and unanswered providers each say what to do " + scheme, async ({ browser }) => {
    const { shoot, toProviders, done } = await open(browser, scheme, "providers=broken");
    const row = await toProviders();
    await expect(row("codex")).toContainText("codex exited with code 1");
    await expect(row("codex").getByRole("button", { name: "Reinstall" })).toBeEnabled();
    await expect(row("claudeAgent").locator("code")).toHaveText("claude auth login");
    await expect(row("claudeAgent").getByRole("button", { name: "Check again" })).toBeEnabled();
    await expect(row("antigravity")).toHaveAttribute("data-welcome-step", "recheck");
    await expect(row("antigravity")).toContainText("The check took too long.");
    await shoot("5b-providers-broken", ".welcome-providers");
    await done();
  });

  test("a computer that joined others is offered the Hub " + scheme, async ({ browser }) => {
    let armed: unknown = null;
    const { page, shoot, done } = await open(browser, scheme, "joined=1");
    await page.route(HOST + "/**", (route) => {
      const headers = { "access-control-allow-origin": "*", "access-control-allow-headers": "*", "access-control-allow-methods": "*" };
      const name = new URL(route.request().url()).pathname;
      if (route.request().method() === "OPTIONS") return route.fulfill({ status: 204, headers });
      if (name.endsWith("/replace-device/arm")) armed = route.request().postDataJSON();
      if (!name.includes("/replace-device/")) return route.fulfill({ status: 404, headers, body: "{}" });
      const phase = armed === null ? null : "replicating_copy";
      return route.fulfill({ status: 200, headers, contentType: "application/json", body: JSON.stringify({ active: armed !== null, phase, targetNodeId: "new", currentHubNodeId: "old", replacingNodeId: armed === null ? null : "old", canRetirePrevious: false, error: null }) });
    });
    // The offer reads the host's answer when its step opens, so that step is opened again with the host in place.
    await page.locator('[data-welcome-step="machines"]').getByRole("button", { name: "Continue" }).click();
    await page.evaluate((base) => {
      (window as unknown as { goat2Host: unknown }).goat2Host = { wsUrl: base.replace("http", "ws") + "/ws", token: "e2e-token" };
      const machine = (nodeId: string, name: string, local: boolean) => ({ status: { machine: { nodeId, name }, state: "online", enabled: true, version: "2.1.0", ...(local ? {} : { path: "relay" }) }, work: { running: 0, attention: 0, agents: [] } });
      (window as unknown as { __welcomeFake: { showFleetSnapshot(s: unknown): void } }).__welcomeFake.showFleetSnapshot({ machines: [machine("new", "MacBook Pro", true), machine("old", "Old MacBook", false)], home: { nodeId: "old", voterCount: 1, healthy: true } });
    }, HOST);
    await page.getByRole("button", { name: "Back", exact: true }).click();
    await expect(page.locator("[data-welcome-hub-offer]")).toContainText("Old MacBook");
    await shoot("6a-welcome-hub-offer", '[data-welcome-step="machines"]');
    await page.locator("[data-welcome-move-hub]").click();
    await expect(page.locator('[data-replace-progress="replicating_copy"]')).toBeVisible();
    expect(armed).toEqual({ preferMakeHub: true, replacingNodeId: "old", expectedPreviousHubNodeId: "old" });
    await shoot("6b-welcome-hub-moving", '[data-welcome-step="machines"]');
    await page.getByRole("button", { name: "Continue" }).click();
    await expect(page.getByRole("region", { name: "Connect your agents" })).toBeVisible();
    await done();
  });
}

test("the provider step fits a narrow window", async ({ browser }) => {
  const { page, toProviders, done } = await open(browser, "light", "providers=broken", 390);
  await toProviders();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await done();
});
