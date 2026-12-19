// Settings > Phone & Devices: the two opt-in Phone Use guards (blockSensitiveApps, phoneSecureScreenCurtain) start off,
// and turning one on shows it on. Serves a device state on /api/device/* that follows configure requests. UX_SHOT_DIR
// saves a screenshot per color scheme, before and after the curtain is turned on.
import { expect, test } from "@playwright/test";
import { mkdirSync } from "node:fs";

const baseState = {
  hosts: [{ id: "local", kind: "local", label: "This machine", platforms: [{ platform: "android", available: true }], hubInstalled: true, agentDeviceInstalled: true }],
  hostStatus: "ready",
  hostStatuses: { local: { status: "ready" } },
  devices: [{ hostId: "local", id: "R5CT1FOLD4", platform: "android", name: "Galaxy Z Fold4", version: "14", booted: true, physical: true, transport: "usb", allowControl: true }],
  sessions: [],
  onboardingCompleted: true,
  agentAccessEnabled: true,
  blockSensitiveApps: false,
  phoneSecureScreenCurtain: false,
  hubBasePath: "/api/device-hub",
  revision: 1,
};

for (const scheme of ["light", "dark"] as const) {
  test(`phone use guards start off and can be turned on (${scheme})`, async ({ page }) => {
    const state: Record<string, unknown> = { ...baseState };
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.route("**/api/device/physical-ios/devices", (route) => route.fulfill({ json: { devices: [] } }));
    await page.route("**/api/device/**", async (route) => {
      if (route.request().url().endsWith("/api/device/configure")) {
        const body = (route.request().postDataJSON() ?? {}) as Record<string, unknown>;
        for (const key of ["blockSensitiveApps", "phoneSecureScreenCurtain"]) if (typeof body[key] === "boolean") state[key] = body[key];
        state.revision = Number(state.revision) + 1;
      }
      await route.fulfill({ json: state });
    });
    await page.route("**/api/device-hub/ticket", (route) => route.fulfill({ json: { ticket: "t", expiresAtMs: 0, expiresInSecs: 60 } }));
    await page.addInitScript(() => { (window as unknown as { goat2Host: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:9/ws", token: "e2e" }; });
    await page.goto("/?fake=1");
    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    await page.locator("[data-settings-nav]").getByRole("button", { name: "Phone & Devices", exact: true }).click();
    const root = page.locator('[data-settings-page="devices"]');
    const sensitive = root.getByRole("switch", { name: "Block sensitive apps" });
    const curtain = root.getByRole("switch", { name: "Curtain secure Android screens" });
    await expect(sensitive).toHaveAttribute("aria-checked", "false");
    await expect(curtain).toHaveAttribute("aria-checked", "false");
    await expect(curtain).toBeEnabled();
    await curtain.scrollIntoViewIfNeeded();
    const dir = process.env.UX_SHOT_DIR;
    if (dir) mkdirSync(dir, { recursive: true });
    if (dir) await page.screenshot({ path: `${dir}/phone-guards-default-${scheme}.png`, animations: "disabled" });
    await curtain.click();
    await expect(curtain).toHaveAttribute("aria-checked", "true");
    await expect(curtain).toBeEnabled();
    await expect(sensitive).toHaveAttribute("aria-checked", "false");
    if (dir) await page.screenshot({ path: `${dir}/phone-guards-curtain-on-${scheme}.png`, animations: "disabled" });
  });
}
