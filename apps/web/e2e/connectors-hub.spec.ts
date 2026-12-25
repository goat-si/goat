// Personal Extensible Bot Connectors Phase 1 E2E & visual evidence:
// Captures Light & Dark Chromium screenshots of Connectors Hub (with Draft->Send approval card,
// installed connectors + multi-account chips, channels, standing grants) and Starter Catalog dialog.
import { expect, test } from "@playwright/test";
import { mkdirSync } from "node:fs";

const shots = `${process.env.HOME}/.cache/goat2/scratch/connectors-phase1/screenshots`;
mkdirSync(shots, { recursive: true });

const MOCK_HOST = "http://127.0.0.1:41999";

const MOCK_SNAPSHOT = {
  machineId: "local",
  isLocal: true,
  botConnectorScopesSupported: true,
  connectors: [
    {
      id: "gmail",
      displayName: "Gmail",
      tier: "tier1_mcp",
      origin: "catalog",
      placement: { kind: "remote_url" },
      enabled: true,
      onboardingState: "connected",
      accounts: [
        { id: "work", label: "Work", authKind: "oauth", isDefault: true, needsSignIn: false },
        { id: "personal", label: "Personal", authKind: "oauth", isDefault: false, needsSignIn: false },
      ],
      customInstructions: "Keep executive replies concise and never include confidential IDs.",
      surfaceHash: "sha256:aaa",
      consentedSurfaceHash: "sha256:aaa",
      health: "healthy",
      healthDetail: "Bring your own Google OAuth Client ID or use IMAP/SMTP while public verification is pending.",
      spec: {
        tierKind: "mcp",
        transport: "streamable_http",
        url: "https://gmailmcp.googleapis.com/mcp/v1",
        args: [],
        oauth_supported: true,
        byo_client_id_supported: true,
        requires_macos_automation: false,
        requires_draft_to_send_approval: true,
      },
      catalogPresetId: "gmail",
    },
    {
      id: "apple-apps",
      displayName: "Apple Apps",
      tier: "tier1_mcp",
      origin: "catalog",
      placement: { kind: "machine_bound", machineId: "mac-studio" },
      enabled: true,
      onboardingState: "connected",
      accounts: [],
      surfaceHash: "sha256:bbb",
      consentedSurfaceHash: "sha256:bbb",
      health: "healthy",
      healthDetail: "macOS Notes, Reminders, Calendar, Mail, and Contacts (callable remotely over Pen 2).",
      spec: {
        tierKind: "mcp",
        transport: "stdio",
        command: "npx",
        args: ["-y", "@goat2/apple-apps-mcp"],
        oauth_supported: false,
        byo_client_id_supported: false,
        requires_macos_automation: true,
        requires_draft_to_send_approval: false,
      },
      catalogPresetId: "apple-apps",
    },
  ],
  catalog: [
    {
      id: "github",
      displayName: "GitHub",
      category: "first_party_channel",
      tier: "tier1_mcp",
      availability: "ready",
      authMode: "first_party_channel",
      requiresAppRegistration: false,
      description: "Built-in GitHub App and Source Control integration for repositories, pull requests, and reviews.",
      transport: "builtin",
      oauthSupported: false,
      byoClientIdSupported: false,
      requiresDraftToSendApproval: false,
      macosOnly: false,
      guidanceNote: "Manage GitHub sign-in in Settings > Source Control.",
      channelPlatform: "github",
    },
    {
      id: "notion",
      displayName: "Notion",
      category: "official_remote_mcp",
      tier: "tier1_mcp",
      availability: "ready",
      authMode: "oauth_dcr",
      requiresAppRegistration: false,
      description: "Search and edit Notion workspaces, databases, and pages.",
      defaultUrl: "https://mcp.notion.com/mcp",
      transport: "streamable_http",
      oauthSupported: true,
      byoClientIdSupported: true,
      requiresDraftToSendApproval: false,
      macosOnly: false,
    },
    {
      id: "linear",
      displayName: "Linear",
      category: "official_remote_mcp",
      tier: "tier1_mcp",
      availability: "ready",
      authMode: "oauth_dcr",
      requiresAppRegistration: false,
      description: "Triage issues, cycles, and project roadmaps in Linear.",
      defaultUrl: "https://mcp.linear.app/mcp",
      transport: "streamable_http",
      oauthSupported: true,
      byoClientIdSupported: true,
      requiresDraftToSendApproval: false,
      macosOnly: false,
    },
    {
      id: "figma",
      displayName: "Figma",
      category: "official_remote_mcp",
      tier: "tier1_mcp",
      availability: "ready",
      authMode: "oauth_dcr",
      requiresAppRegistration: false,
      description: "Inspect Figma designs, components, and design tokens.",
      defaultUrl: "https://mcp.figma.com/mcp",
      transport: "streamable_http",
      oauthSupported: true,
      byoClientIdSupported: true,
      requiresDraftToSendApproval: false,
      macosOnly: false,
    },
    {
      id: "gmail",
      displayName: "Gmail",
      category: "google_workspace",
      tier: "tier1_mcp",
      availability: "ready",
      authMode: "oauth_byo_client_id",
      requiresAppRegistration: true,
      description: "Official Google Workspace Gmail MCP with mandatory Draft-to-Send human approval.",
      defaultUrl: "https://gmailmcp.googleapis.com/mcp/v1",
      transport: "streamable_http",
      oauthSupported: true,
      byoClientIdSupported: true,
      requiresDraftToSendApproval: true,
      macosOnly: false,
      guidanceNote: "Supports BYO Google OAuth Client ID or existing IMAP/SMTP while public verification is pending.",
    },
    {
      id: "google-calendar",
      displayName: "Google Calendar",
      category: "google_workspace",
      tier: "tier1_mcp",
      availability: "ready",
      authMode: "oauth_byo_client_id",
      requiresAppRegistration: true,
      description: "Read and manage Google Calendar events and availability.",
      defaultUrl: "https://calendarmcp.googleapis.com/mcp/v1",
      transport: "streamable_http",
      oauthSupported: true,
      byoClientIdSupported: true,
      requiresDraftToSendApproval: false,
      macosOnly: false,
    },
    {
      id: "apple-apps",
      displayName: "Apple Apps",
      category: "local_desktop_mcp",
      tier: "tier1_mcp",
      availability: "ready",
      authMode: "local_stdio",
      requiresAppRegistration: false,
      description: "Local macOS Notes, Reminders, Calendar, Mail, and Contacts.",
      transport: "stdio",
      oauthSupported: false,
      byoClientIdSupported: false,
      requiresDraftToSendApproval: false,
      macosOnly: true,
      guidanceNote: "Requires macOS Automation permission. Callable remotely over Pen 2 without syncing tokens.",
    },
    {
      id: "generic-rest-api-key",
      displayName: "Generic REST + API Key",
      category: "declarative_template",
      tier: "tier2_declarative",
      availability: "phase2_declarative",
      authMode: "phase2_declarative",
      requiresAppRegistration: false,
      description: "Non-Turing JSON-Path + template REST connector recipe (coming in Phase 2).",
      transport: "declarative_http",
      oauthSupported: false,
      byoClientIdSupported: false,
      requiresDraftToSendApproval: false,
      macosOnly: false,
      phase2RecipeKind: "generic_rest_api_key",
    },
  ],
  channels: [
    { platform: "github", displayName: "GitHub", connected: true, settingsPath: "/settings/source-control" },
    { platform: "slack", displayName: "Slack", connected: true, settingsPath: "/settings/bots-channels?channel=slack" },
    { platform: "discord", displayName: "Discord", connected: false, settingsPath: "/settings/bots-channels?channel=discord" },
    { platform: "telegram", displayName: "Telegram", connected: false, settingsPath: "/settings/bots-channels?channel=telegram" },
  ],
  standingGrants: [
    {
      grantId: "sg_ops_1",
      accountId: "work",
      connectorId: "slack",
      action: "post_message",
      recipientOrTarget: "#ops-alerts",
      createdAtMs: 1765670400000,
      label: "Daily deploy alerts",
    },
  ],
  pendingApprovals: [
    {
      kind: "draft_to_send",
      approvalId: "cap_draft_send_1",
      approvalHash: "sha256:999888",
      connectorId: "gmail",
      accountId: "work",
      fromLabel: "Work <work@example.com>",
      to: ["partner@example.com"],
      cc: ["ops@example.com"],
      bcc: ["audit@example.com"],
      subject: "Q4 Release Readiness Summary",
      bodyPreview: "Hi team,\n\nAttached is the Q4 release checklist for final sign-off.",
      attachmentNames: ["q4-checklist.pdf"],
      draftId: "draft_42",
      effectivePayloadHash: "sha256:feedbeef",
      policyVersion: 2,
      enforcedEvenAtFullAccess: true,
      origin: {
        threadId: "thr_sub_9",
        parentThreadId: "thr_main_1",
        botName: "Ops Bot",
        role: "subagent",
        depth: 1,
      },
      expiresAtMs: 1900000000000,
    },
  ],
};

for (const theme of ["light", "dark"] as const) {
  test(`Connectors Hub + Starter Catalog visual proof (${theme})`, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.emulateMedia({ colorScheme: theme });
    await page.route("**/api/connectors/**", async (route) => {
      if (route.request().method() === "GET") {
        await route.fulfill({
          status: 200,
          contentType: "application/json",
          headers: { "cache-control": "no-store" },
          body: JSON.stringify(MOCK_SNAPSHOT),
        });
        return;
      }
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        headers: { "cache-control": "no-store" },
        body: JSON.stringify({ ok: true }),
      });
    });

    await page.goto("/?fake=1");
    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    await page.locator("[data-settings-nav]").getByRole("button", { name: "Skills & MCP", exact: true }).click();

    const hub = page.locator("#connectors-hub");
    await expect(hub).toBeVisible();
    await expect(hub.locator("[data-connector-card=\"gmail\"]")).toBeVisible();
    await expect(hub.locator("[data-connector-oauth-login=\"gmail\"]")).toBeVisible();
    await expect(hub.locator("[data-connector-approval-card=\"draft_to_send\"]")).toBeVisible();
    await expect(hub.locator("[data-draft-send-bcc]")).toContainText("audit@example.com");
    // The mocked host is an older one that still sends GitHub. It is signed in to under Source Control.
    await expect(hub.locator("[data-connector-channel=\"slack\"]")).toBeVisible();
    await expect(hub.locator("[data-connector-channel=\"github\"]")).toHaveCount(0);
    await expect(hub.locator("[data-connectors-standing-grants]")).toContainText("#ops-alerts");

    // Verify brand SVG chips render with strict bounded dimensions and every state text stays on one line.
    const hubChipStats = await hub.evaluate((root) => {
      const chips = Array.from(root.querySelectorAll("[data-connector-brand-chip]"));
      const badChips = chips.filter((el) => {
        const rect = el.getBoundingClientRect();
        const svg = el.querySelector("svg");
        return !svg || rect.width < 18 || rect.width > 34 || rect.height < 18 || rect.height > 34;
      });
      const states = Array.from(root.querySelectorAll("[data-status-pill]"));
      const tallStates = states
        .filter((el) => el.getBoundingClientRect().height > 26)
        .map((el) => `${el.textContent?.trim()}:${Math.round(el.getBoundingClientRect().height)}`);
      return { chipCount: chips.length, badChips: badChips.length, stateCount: states.length, tallStates };
    });
    expect(hubChipStats.chipCount).toBeGreaterThanOrEqual(6);
    expect(hubChipStats.badChips).toBe(0);
    expect(hubChipStats.stateCount).toBeGreaterThan(0);
    expect(hubChipStats.tallStates).toEqual([]);

    await hub.scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${shots}/connectors-hub-${theme}.png`, fullPage: false });

    // Scroll to installed connectors + channels + standing grants and capture lower view
    await hub.locator("[data-connectors-standing-grants]").scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${shots}/connectors-hub-lower-${theme}.png`, fullPage: false });

    // Scroll back up, open Starter Catalog dialog and capture top + lower modal (Apple Apps & Phase 2)
    await hub.locator("[data-connectors-add-btn]").scrollIntoViewIfNeeded();
    await hub.locator("[data-connectors-add-btn]").click();
    const dialog = page.locator("[data-connector-catalog-dialog]");
    await expect(dialog).toBeVisible();
    await expect(dialog).toHaveCSS("opacity", "1");
    await expect(dialog.locator("[data-catalog-entry=\"gmail\"]")).toBeVisible();
    await expect(dialog.locator("[data-catalog-entry=\"github\"]")).toHaveCount(0);
    await expect(dialog.locator("[data-catalog-entry=\"apple-apps\"]")).toBeVisible();
    await expect(dialog.locator("[data-catalog-entry=\"generic-rest-api-key\"]")).toBeVisible();
    const catalogChipStats = await dialog.evaluate((root) => {
      const chips = Array.from(root.querySelectorAll("[data-connector-brand-chip]"));
      const badChips = chips.filter((el) => {
        const rect = el.getBoundingClientRect();
        const svg = el.querySelector("svg");
        return !svg || rect.width < 18 || rect.width > 34 || rect.height < 18 || rect.height > 34;
      });
      const states = Array.from(root.querySelectorAll("[data-status-pill]"));
      const tallStates = states
        .filter((el) => el.getBoundingClientRect().height > 26)
        .map((el) => `${el.textContent?.trim()}:${Math.round(el.getBoundingClientRect().height)}`);
      return { chipCount: chips.length, badChips: badChips.length, stateCount: states.length, tallStates };
    });
    expect(catalogChipStats.chipCount).toBeGreaterThanOrEqual(5);
    expect(catalogChipStats.badChips).toBe(0);
    expect(catalogChipStats.stateCount).toBeGreaterThan(0);
    expect(catalogChipStats.tallStates).toEqual([]);
    await page.screenshot({
      path: `${shots}/connectors-catalog-${theme}.png`,
      fullPage: false,
      animations: "disabled",
    });
    await dialog.locator("[data-catalog-entry=\"generic-rest-api-key\"]").scrollIntoViewIfNeeded();
    await page.screenshot({
      path: `${shots}/connectors-catalog-lower-${theme}.png`,
      fullPage: false,
      animations: "disabled",
    });
  });
}
