// Issue 5564 evidence: Settings > Phone & Devices when physical iPhone and iPad discovery answers 503. A Linux host that
// cannot reach usbmuxd names the usbmuxd step beside Refresh; once Refresh reads the list the step is gone. Captures go to
// the test output folder and, when GOAT2_EVIDENCE_DIR is set, to that folder for the PR.
import { expect, test } from "@playwright/test";
import { copyFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";

const USBMUXD_STEP =
  "This machine can’t reach usbmuxd, the Linux service that finds iPhones and iPads connected by USB. Install usbmuxd, check that it’s running and that GOAT can use it, connect the iPhone or iPad by USB, then select Refresh.";

const state = {
  hosts: [{ id: "local", kind: "local", label: "This machine", platforms: [{ platform: "ios", available: true }, { platform: "android", available: true }], hubInstalled: true, agentDeviceInstalled: true }],
  hostStatus: "ready",
  hostStatuses: { local: { status: "ready" } },
  devices: [
    { hostId: "local", id: "SIM-1", platform: "ios", name: "GOAT Dev iPhone", version: "iOS 26.0", booted: true, physical: false },
    { hostId: "local", id: "emulator-5554", platform: "android", name: "goat-dev", version: "16", booted: true, physical: false },
  ],
  sessions: [],
  onboardingCompleted: true,
  agentAccessEnabled: false,
  hubBasePath: "/api/device-hub",
  revision: 1,
};

for (const theme of ["light", "dark"] as const) {
  test(`Phone & Devices names the usbmuxd step for a physical discovery 503 (${theme})`, async ({ page }, testInfo) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.emulateMedia({ colorScheme: theme });
    let physical: { status: number; body: unknown } = {
      status: 503,
      body: {
        ok: false,
        code: "sidecar_unavailable",
        message: "Device service unavailable",
        recovery: "usbmuxd_unreachable",
        hint: "usbmuxd is not reachable on this Linux machine: install usbmuxd, check that it is running and that GOAT can use it, connect the iPhone or iPad by USB, then retry.",
      },
    };
    // Playwright runs the newest matching route first: the physical list route is registered after the general one.
    await page.route("**/api/device/**", (route) => route.fulfill({ json: state }));
    await page.route("**/api/device-hub/ticket", (route) => route.fulfill({ json: { ticket: "t", expiresAtMs: 0, expiresInSecs: 60 } }));
    await page.route("**/api/device/physical-ios/devices", (route) => route.fulfill({ status: physical.status, json: physical.body }));
    await page.addInitScript(() => { (window as unknown as { goat2Host: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:9/ws", token: "e2e" }; });
    await page.goto("/?fake=1");
    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    await page.locator("[data-settings-nav]").getByRole("button", { name: "Phone & Devices", exact: true }).click();

    const step = page.locator('[data-physical-recovery="usbmuxd_unreachable"]');
    await expect(step).toHaveText(USBMUXD_STEP);
    const block = page.locator("[data-physical-devices-error]");
    await expect(block.getByRole("button", { name: "Refresh" })).toBeEnabled();
    await block.scrollIntoViewIfNeeded();
    const shot = testInfo.outputPath(`issue5564-usbmuxd-step-${theme}.png`);
    await page.screenshot({ path: shot });
    const evidence = process.env.GOAT2_EVIDENCE_DIR;
    if (evidence) {
      mkdirSync(evidence, { recursive: true });
      copyFileSync(shot, join(evidence, `issue5564-usbmuxd-step-${theme}.png`));
    }

    physical = { status: 200, body: { devices: [] } };
    await block.getByRole("button", { name: "Refresh" }).click();
    await expect(page.locator("[data-physical-devices-empty]")).toBeVisible();
    await expect(page.locator("[data-physical-recovery]")).toHaveCount(0);
  });
}
