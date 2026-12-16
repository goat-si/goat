import { expect, test, type Page } from "@playwright/test";

// Option C evidence: the Update dialog on a Child (a travel laptop) that reads the fleet through its Pen Hub. The fake
// host answers the check as goat2-host does there: this machine's own rows, the Hub's rows marked as the Hub, the
// siblings as the Hub saw them; or this machine alone with one notice when the Hub cannot be reached.
const HUB = "goat2-pen-mbp-hub";
const behind = { updateAvailable: true, selectable: true };
const NEW = "0.1.0-nightly.20261216.2";
const OLD = "0.1.0-nightly.20261215.1";
const server = (id: string, host: string, label: string, current: string, available: string, over: Record<string, unknown> = {}) => ({
  id, host, machineLabel: label, platform: "darwin-arm64", isLocal: host === "local", kind: "host_server",
  currentVersion: current, availableVersion: available, ...(current === available ? { updateAvailable: false, selectable: false, reason: "up_to_date" } : behind), ...over,
});
const runtime = (target: string, host: string, label: string, name: string, current: string, available: string, over: Record<string, unknown> = {}) => ({
  id: target + ":" + name, host, machineLabel: label, runtime: name, kind: name === "opencodex" ? "opencodex" : "provider_cli", openCodexRole: null,
  currentVersion: current, availableVersion: available, ...(current === available ? { updateAvailable: false, selectable: false, reason: "up_to_date" } : behind), ...over,
});
const local = {
  appAndServers: [server("local:server", "local", "travel-mac", OLD, NEW)],
  runtimes: [
    runtime("local", "local", "travel-mac", "codex", "0.177.0", "0.178.0"),
    runtime("local", "local", "travel-mac", "agy", "1.5.32", "1.5.32"),
    runtime("local", "local", "travel-mac", "cursor", "2026.12.10", "2026.12.15"),
  ],
  autoUpdate: [{
    host: "local",
    state: {
      runtimes: true, servers: true, outcome: "updated", detail: "Antigravity 1.5.31 → 1.5.32", at: "2026-12-16T09:40:00.000Z",
      needsPerson: "Cursor: Not signed in on that machine: sign in there first (Cursor Agent: agent login), then update it again",
    },
  }],
};
const SCENARIOS = {
  proxied: {
    checkedAt: "2026-12-16T10:00:00.000Z", checkingMore: false,
    appAndServers: [
      ...local.appAndServers,
      server("dev-hub:server", HUB, "mbp-hub", OLD, NEW, { isHome: true }),
      server("dev-lidge:server", "goat2-pen-lidge", "lidge", OLD, NEW, { platform: "linux-x64" }),
      server("dev-studio:server", "goat2-pen-mac-studio", "mac-studio", NEW, NEW),
    ],
    runtimes: [
      ...local.runtimes,
      runtime("dev-hub", HUB, "mbp-hub", "codex", "0.177.0", "0.178.0"),
      runtime("dev-hub", HUB, "mbp-hub", "opencodex", "0.9.4", "0.9.5", { openCodexRole: "home" }),
      runtime("dev-lidge", "goat2-pen-lidge", "lidge", "codex", "0.178.0", "0.178.0"),
      runtime("dev-studio", "goat2-pen-mac-studio", "mac-studio", "opencodex", "0.9.4", "0.9.5", { openCodexRole: "child" }),
    ],
    autoUpdate: local.autoUpdate,
  },
  offline: {
    checkedAt: "2026-12-16T10:00:00.000Z", checkingMore: false, ...local,
    errors: [{ host: HUB, reason: "hub_unreachable", error: "mbp-hub is this fleet's Hub and cannot be reached over Pen: offline." }],
  },
};

async function open(page: Page, scenario: keyof typeof SCENARIOS, scheme: "light" | "dark") {
  await page.addInitScript((value) => { (globalThis as Record<string, unknown>)["__CHILD_HUB_CHECK"] = value; }, JSON.stringify(SCENARIOS[scenario]));
  await page.route("**/goat2-client/src/fleetUpdateRpc.ts*", async (route) => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /check\(raw, nowIso\)\s*\{/;
    if (!marker.test(source)) throw new Error("Fake fleet check not found");
    const inject = 'const childHub = globalThis.__CHILD_HUB_CHECK; if (typeof childHub === "string") return JSON.parse(childHub);';
    await route.fulfill({ response, body: source.replace(marker, (head) => head + inject) });
  });
  await page.emulateMedia({ colorScheme: scheme });
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.locator('[data-fleet-update-trigger="sidebar"]').click();
  const dialog = page.locator("[data-fleet-update-dialog]");
  await expect(dialog).toBeVisible();
  return dialog;
}

const shots = process.env.GOAT2_CHILD_HUB_SHOTS;

for (const scheme of ["light", "dark"] as const) {
  test(`a Child lists the fleet through its Hub (${scheme})`, async ({ page }) => {
    const dialog = await open(page, "proxied", scheme);
    await expect(dialog.locator('[data-fleet-row="dev-hub:server"]')).toContainText("Home");
    await expect(dialog.locator('[data-fleet-row="local:server"]')).toHaveCount(1);
    await expect(dialog.locator("[data-fleet-host-notice]")).toHaveCount(0);
    if (shots) await dialog.screenshot({ path: `${shots}/child-hub-proxied-apps-${scheme}.png`, animations: "disabled" });
    await page.locator('[data-fleet-tab="runtimes"]').click();
    const here = dialog.locator('[data-fleet-machine="local"]');
    await here.locator("[data-fleet-machine-toggle]").click();
    await expect(here.locator("[data-fleet-auto-update-needs-person]")).toContainText("Waiting for you: Cursor");
    await expect(here.locator('[data-fleet-auto-update="failed"]')).toHaveCount(0);
    if (shots) await dialog.screenshot({ path: `${shots}/child-hub-proxied-runtimes-${scheme}.png`, animations: "disabled" });
  });

  test(`a Child shows itself and one Hub notice when the Hub is offline (${scheme})`, async ({ page }) => {
    const dialog = await open(page, "offline", scheme);
    const notice = dialog.locator("[data-fleet-host-notice]");
    await expect(notice).toHaveCount(1);
    await expect(notice).toContainText("through mbp-hub, its Hub, which cannot be reached right now");
    await expect(dialog.locator('[data-fleet-row="local:server"]')).toHaveCount(1);
    if (shots) await dialog.screenshot({ path: `${shots}/child-hub-offline-apps-${scheme}.png`, animations: "disabled" });
    await page.locator('[data-fleet-tab="runtimes"]').click();
    const hub = dialog.locator('[data-fleet-machine="' + HUB + '"]');
    await expect(hub).toContainText("Only this machine is shown");
    await expect(hub.locator('[role="alert"]')).toHaveCount(0);
    if (shots) await dialog.screenshot({ path: `${shots}/child-hub-offline-runtimes-${scheme}.png`, animations: "disabled" });
  });
}
