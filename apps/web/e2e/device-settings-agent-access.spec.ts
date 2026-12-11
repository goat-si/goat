// Plan 2026-12-09 S11 evidence: Settings > Devices with agent device access placed directly under Device support.
// Serves a device state on /api/device/* so the page renders a realistic machine (simulators, a USB iPhone, an
// Android phone) and captures before/after screenshots (stage from S11_STAGE) into the lane scratch folder.
import { expect, test } from "@playwright/test";
import { mkdirSync } from "node:fs";

const shots = `${process.env.HOME}/.cache/goat2/scratch/s11_device_settings`;
const stage = process.env.S11_STAGE ?? "after";
mkdirSync(shots, { recursive: true });

const state = {
  hosts: [{ id: "local", kind: "local", label: "This machine", platforms: [{ platform: "ios", available: true }, { platform: "android", available: true }], hubInstalled: true, agentDeviceInstalled: true }],
  hostStatus: "ready",
  hostStatuses: { local: { status: "ready" } },
  devices: [
    { hostId: "local", id: "SIM-1", platform: "ios", name: "GOAT Dev iPhone", version: "iOS 26.0", booted: true, physical: false },
    { hostId: "local", id: "SIM-2", platform: "ios", name: "GOAT Dev iPad", version: "iOS 26.0", booted: false, physical: false },
    { hostId: "local", id: "00008140-001A2B3C4D5E", platform: "ios", name: "Jun's iPhone", version: "iOS 26.1", booted: true, physical: true, transport: "usb", allowControl: true, paused: false },
    { hostId: "local", id: "R5CT1ABC", platform: "android", name: "Pixel 9", version: "16", booted: true, physical: true, transport: "usb", allowControl: true },
  ],
  sessions: [],
  onboardingCompleted: true,
  agentAccessEnabled: false,
  hubBasePath: "/api/device-hub",
  revision: 1,
};

for (const theme of ["light", "dark"] as const) {
  test(`S11 Settings > Devices agent access placement ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.emulateMedia({ colorScheme: theme });
    await page.route("**/api/device/physical-ios/devices", (route) => route.fulfill({ json: { devices: [] } }));
    await page.route("**/api/device/**", (route) => route.fulfill({ json: state }));
    await page.route("**/api/device-hub/ticket", (route) => route.fulfill({ json: { ticket: "t", expiresAtMs: 0, expiresInSecs: 60 } }));
    // The device page reads this machine's device service over HTTP beside the host socket; the routes above
    // answer it, while the rest of the app stays on the fake host.
    await page.addInitScript(() => { (window as unknown as { goat2Host: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:9/ws", token: "e2e" }; });
    await page.goto("/?fake=1");
    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    await page.locator("[data-settings-nav]").getByRole("button", { name: "Phone & Devices", exact: true }).click();
    const pageRoot = page.locator('[data-settings-page="devices"]');
    await expect(pageRoot.getByRole("switch", { name: "Device support" })).toBeVisible();
    const agent = pageRoot.getByRole("switch", { name: "Allow agents to control devices" });
    await expect(agent).toBeAttached();
    const box = await agent.boundingBox();
    await page.screenshot({ path: `${shots}/${stage}-devices-${theme}.png` });
    // After S11 the agent switch is visible without scrolling (above the fold at 1280x800).
    if (stage === "after") expect(box && box.y + box.height <= 800, `agent switch at ${JSON.stringify(box)}`).toBe(true);
  });
}
