// Add a machine onboarding redesign E2E:
// 1. Scroll & viewport discipline at 1280x720, 1280x800, 1440x900 with 22 tailnet peers (Light & Dark).
// 2. Pen 2 Desktop-to-Desktop invite generation (token + macOS/Linux & Windows PowerShell commands) and join flow.
// 3. Accurate Tailscale fleet deduplication (Ready to connect vs collapsible Already in your fleet), search, and guided Windows connect.
// 4. Progressive disclosure for SSH Advanced + trust review.
import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const SHOT_DIR = process.env.ADD_MACHINE_SHOT_DIR;
if (SHOT_DIR) mkdirSync(SHOT_DIR, { recursive: true });

async function saveShot(page: Page, name: string) {
  const target = SHOT_DIR ? join(SHOT_DIR, name) : test.info().outputPath(name);
  await page.screenshot({ path: target });
}

async function seedAddMachineScene(page: Page) {
  await page.goto("/?fake=settings-general");
  await page.getByRole("button", { name: "Machines", exact: true }).or(page.getByRole("link", { name: "Machines", exact: true })).first().click();
  await expect(page.locator('[data-settings-page="machines"]')).toBeVisible();

  await page.evaluate(() => {
    const host = (window as unknown as {
      __goat2FakeHost: {
        showFleetSnapshot(s: unknown): void;
        serveMachineIdentity(i: unknown): void;
        serveLanConnections(o: unknown): void;
        serveMachineInvite(s: unknown): void;
        serveSshConnect(hosts: unknown[], joins: Record<string, unknown>): void;
        serveTailnetPeers(list: unknown): void;
      };
    }).__goat2FakeHost;
    host.showFleetSnapshot({
      machines: [
        { status: { machine: { nodeId: "local-mbp", name: "workstation" }, state: "online" } },
        { status: { machine: { nodeId: "node-studio", name: "studio" }, state: "online" } },
        { status: { machine: { nodeId: "node-linux", name: "linux-box" }, state: "online" } },
        { status: { machine: { nodeId: "node-pro2", name: "pro-two" }, state: "online" } },
        { status: { machine: { nodeId: "node-air", name: "air-book" }, state: "online" } },
        { status: { machine: { nodeId: "node-mini", name: "mini-box" }, state: "online" } },
        { status: { machine: { nodeId: "node-win", name: "desktop-win01" }, state: "online" } },
      ],
      alerts: [],
    });
    host.serveMachineIdentity({
      ownerName: "Owner",
      machineName: "workstation",
      account: "account",
      tailscale: "running",
      machines: 7,
      needsConfirmation: false,
    });
    host.serveLanConnections({ directModes: true, mode: "off" });
    host.serveMachineInvite({
      invite: {
        token: "goat2pen1_demoInviteToken9876543210",
        relay: "https://relay.goat.example",
        expiresAt: "2026-12-10T00:10:00Z",
        command: "curl -fsSL https://dl.goat.example/install.sh | sh -s -- --join goat2pen1_demoInviteToken9876543210",
        windowsCommand: "irm https://dl.goat.example/install.ps1 | iex; goat2-pen join goat2pen1_demoInviteToken9876543210",
      },
    });
    host.serveSshConnect(
      [
        { target: "build-server", source: "ssh_config" },
        { target: "goat2-devbox-1a2b3c4d", source: "goat" },
      ],
      { "build-server": { nodeId: "node-build", name: "build-server" } },
    );

    const peers = [
      // 6 already-connected fleet machines (including localized OS hostnames that differ from Pen aliases)
      { name: "Owner's Studio", dnsName: "studio.tail1.ts.net", fleetNodeId: "node-studio", address: "100.126.174.11", goat: false, os: "macos" },
      { name: "Linux-AI-Host", dnsName: "linux-box.tail1.ts.net", fleetNodeId: "node-linux", address: "100.100.125.116", goat: false, os: "linux" },
      { name: "Workstation Pro (2)", dnsName: "pro-two.tail1.ts.net", fleetNodeId: "node-pro2", address: "100.107.184.60", goat: false, os: "macos" },
      { name: "Team MacBook Air", dnsName: "air-book.tail1.ts.net", fleetNodeId: "node-air", address: "100.113.119.52", goat: false, os: "macos" },
      { name: "Desk Mac mini", dnsName: "mini-box.tail1.ts.net", fleetNodeId: "node-mini", address: "100.119.28.16", goat: false, os: "macos" },
      { name: "DESKTOP-WIN01", fleetNodeId: "node-win", address: "100.98.40.1", goat: false, os: "windows" },
      // 16 unlinked tailnet computers (including running GOAT macOS, Windows PC, and headless Linux hosts)
      { name: "Studio-New", address: "100.85.168.63", goat: true, os: "macos" },
      { name: "DESKTOP-WIN02", address: "100.88.192.37", goat: false, os: "windows" },
      ...Array.from({ length: 14 }, (_, i) => ({
        name: `worker-node-${String(i + 1).padStart(2, "0")}`,
        address: `100.70.10.${i + 10}`,
        goat: false,
        os: i % 3 === 0 ? "macos" : i % 3 === 1 ? "linux" : "windows",
      })),
    ];
    host.serveTailnetPeers({ tailscale: "running", peers });
  });
}

test("links to official Tailscale and OpenSSH setup guidance for Windows", async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(navigator, "platform", { value: "Win32" });
  });
  await seedAddMachineScene(page);
  await page.evaluate(() => {
    const host = (window as unknown as {
      __goat2FakeHost: { serveTailnetPeers(list: unknown): void };
    }).__goat2FakeHost;
    host.serveTailnetPeers({ tailscale: "missing", peers: [] });
  });

  await page.locator("[data-machines-add]").click();
  const dialog = page.locator("[data-add-machine-dialog]");
  await dialog.locator('[data-add-machine-tab="tailscale"]').click();
  const download = dialog.getByRole("link", { name: "Download Tailscale" });
  await expect(download).toHaveAttribute("href", "https://tailscale.com/download/windows");
  await download.focus();
  await expect(download).toBeFocused();
  await saveShot(page, "tailscale-windows-download.png");

  await dialog.locator('[data-add-machine-tab="ssh"]').click();
  await expect(dialog.getByText(/Install and start OpenSSH Server on that PC/)).toBeVisible();
  await expect(dialog.getByRole("link", { name: "Windows OpenSSH setup guide" })).toHaveAttribute(
    "href",
    "https://learn.microsoft.com/windows-server/administration/openssh/openssh_install_firstuse",
  );
  await saveShot(page, "ssh-windows-setup.png");
});

for (const scheme of ["light", "dark"] as const) {
  test(`${scheme}: Add a machine never clips at 720p/800p/900p, scrolls 22 tailnet peers, and wires Pen 2 + Tailscale + SSH`, async ({ page }) => {
    const errors: string[] = [];
    page.on("pageerror", (err) => errors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });

    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 1280, height: 720 });
    await seedAddMachineScene(page);

    await page.locator("[data-machines-add]").click();
    const dialog = page.locator("[data-add-machine-dialog]");
    await expect(dialog).toBeVisible();

    // 1. Pen 2 tab is default and generates a single-use invite token + OS commands without clipping.
    await expect(dialog.locator('[data-add-machine-tab="pen"]')).toHaveAttribute("aria-selected", "true");
    await dialog.getByRole("button", { name: "Generate invite code" }).click();
    await expect(dialog.locator("[data-add-machine-invite-token]")).toContainText("goat2pen1_demoInviteToken9876543210");
    await dialog.locator("[data-add-machine-invite-commands] summary").click();
    await expect(dialog.locator("[data-add-machine-invite-command]")).toContainText("curl -fsSL");
    await saveShot(page, `add-machine-pen-${scheme}-720p.png`);

    const penBox = await dialog.boundingBox();
    expect(penBox).not.toBeNull();
    expect(penBox!.y).toBeGreaterThanOrEqual(0);
    expect(penBox!.y + penBox!.height).toBeLessThanOrEqual(720);

    // 2. Tailscale tab with 22 peers: never clips at 720p, body scrolls to bottom, and deduplicates all 6 fleet machines!
    await dialog.locator('[data-add-machine-tab="tailscale"]').click();
    await expect(dialog.locator("[data-add-machine-tailnet-ready]")).toBeVisible();
    await expect(dialog.locator("[data-add-machine-tailnet-ready] [data-add-machine-tailnet-peer]")).toHaveCount(16);
    await expect(dialog.locator("[data-add-machine-tailnet-linked-toggle]")).toContainText("Already in your fleet (6)");

    const tsBox720 = await dialog.boundingBox();
    expect(tsBox720!.y).toBeGreaterThanOrEqual(0);
    expect(tsBox720!.y + tsBox720!.height).toBeLessThanOrEqual(720);

    const body = dialog.locator("[data-add-machine-body]");
    const metrics = await body.evaluate((el) => ({ scrollHeight: el.scrollHeight, clientHeight: el.clientHeight }));
    expect(metrics.scrollHeight).toBeGreaterThan(metrics.clientHeight);
    await saveShot(page, `add-machine-tailscale-${scheme}-720p.png`);

    // Scroll all the way to the bottom and expand Already in your fleet (6).
    await body.evaluate((el) => {
      el.scrollTop = el.scrollHeight;
    });
    const scrolledTop = await body.evaluate((el) => el.scrollTop);
    expect(scrolledTop).toBeGreaterThan(0);

    await dialog.locator("[data-add-machine-tailnet-linked-toggle]").click();
    await body.evaluate((el) => {
      el.scrollTop = el.scrollHeight;
    });
    await expect(dialog.locator('[data-add-machine-tailnet-linked="node-studio"]')).toContainText("studio");
    await expect(dialog.locator('[data-add-machine-tailnet-linked="node-studio"]')).toContainText("In your fleet");
    await expect(dialog.locator('[data-add-machine-tailnet-linked="node-studio"]')).toContainText("Open");
    await saveShot(page, `add-machine-tailscale-linked-${scheme}-720p.png`);

    // Search filters across all 22 peers cleanly.
    const search = dialog.locator("[data-add-machine-tailnet-search]");
    await search.fill("DESKTOP-WIN02");
    await expect(dialog.locator('[data-add-machine-tailnet-peer="100.88.192.37"]')).toBeVisible();
    await dialog.locator('[data-add-machine-tailnet-peer="100.88.192.37"]').click();
    await expect(dialog.locator('[data-add-machine-tailnet-guided="100.88.192.37"]')).toContainText("PowerShell");
    await saveShot(page, `add-machine-tailscale-windows-${scheme}-720p.png`);
    await dialog.getByRole("button", { name: "Back" }).click();
    await search.fill("");

    // Check 1280x800 and 1440x900 viewport containment too.
    for (const vp of [
      { width: 1280, height: 800 },
      { width: 1440, height: 900 },
    ]) {
      await page.setViewportSize(vp);
      const b = await dialog.boundingBox();
      expect(b!.y).toBeGreaterThanOrEqual(0);
      expect(b!.y + b!.height).toBeLessThanOrEqual(vp.height);
    }

    // 3. SSH tab remains clean and functional.
    await dialog.locator('[data-add-machine-tab="ssh"]').click();
    await expect(dialog.locator('input[name="ssh-host"]')).toBeVisible();
    await expect(dialog.locator("[data-add-machine-saved]")).toContainText("goat2-devbox-1a2b3c4d");
    await saveShot(page, `add-machine-ssh-${scheme}-900p.png`);

    await dialog.locator('input[name="ssh-host"]').fill("build-server");
    await dialog.getByRole("button", { name: "Connect" }).click();
    await expect(dialog.getByRole("heading", { name: "Trust this SSH host?" })).toBeVisible();
    await dialog.getByRole("button", { name: "Approve" }).click();
    await expect(dialog.locator("[data-add-machine-ssh-connected]")).toContainText("build-server joined your fleet.");

    expect(errors).toEqual([]);
  });
}
