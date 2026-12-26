// @vitest-environment jsdom
import type { ConnectorApprovalPreview, ConnectorsSnapshot } from "@goat2/contracts-rs";
import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import { OfflineTransport } from "../../host/transport.ts";
import { V1I18n } from "../../i18n.tsx";
import { SETTINGS_CONNECTORS_PATH, SETTINGS_SKILLS_MCP_PATH, resolveSettingsRoute } from "../SettingsMode.tsx";
import { ConnectorApprovalCard } from "./ConnectorApprovalCard.tsx";
import { ConnectorsHubSection } from "./ConnectorsHubSection.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function mount(node: ReactElement) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(<V1I18n>{node}</V1I18n>);
  });
  cleanup = () => {
    act(() => {
      root.unmount();
    });
    container.remove();
  };
  return container;
}

const MOCK_SNAPSHOT: ConnectorsSnapshot = {
  machineId: "local",
  isLocal: true,
  botConnectorScopesSupported: true,
  needsReauthOrDisconnectPurge: [],
  googleDisconnectPurgeSupported: false,
  googleDataPendingPurge: [],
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
      ],
      customInstructions: "Keep replies brief.",
      surfaceHash: "sha256:aaa",
      consentedSurfaceHash: "sha256:aaa",
      health: "healthy",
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
  ],
  catalog: [],
  channels: [
    { platform: "github", displayName: "GitHub", connected: true, settingsPath: "/settings/source-control" },
    { platform: "slack", displayName: "Slack", connected: true, settingsPath: "/settings/bots-channels?channel=slack" },
    { platform: "discord", displayName: "Discord", connected: false, settingsPath: "/settings/bots-channels?channel=discord" },
    { platform: "telegram", displayName: "Telegram", connected: false, settingsPath: "/settings/bots-channels?channel=telegram" },
  ],
  standingGrants: [
    {
      grantId: "sg_1",
      accountId: "work",
      connectorId: "slack",
      action: "post_message",
      recipientOrTarget: "#ops-alerts",
      createdAtMs: 1765670400000,
    },
  ],
  toolTiers: [],
  botReadOnlyAllows: [],
  connectorTools: { gmail: [] },
  pendingApprovals: [
    {
      kind: "draft_to_send",
      approvalId: "cap_send_1",
      approvalHash: "sha256:111",
      connectorId: "gmail",
      accountId: "work",
      fromLabel: "Work <work@example.com>",
      to: ["lead@example.com"],
      cc: ["pm@example.com"],
      bcc: ["audit@example.com"],
      subject: "Q4 Ops Summary",
      bodyPreview: "Please review the attached summary.",
      attachmentNames: ["q4.pdf"],
      effectivePayloadHash: "sha256:222",
      policyVersion: 1,
      enforcedEvenAtFullAccess: true,
      expiresAtMs: 1765679000000,
    },
  ],
};

describe("ConnectorsHubSection & SettingsMode /settings/connectors alias", () => {
  afterEach(() => {
    cleanup?.();
    cleanup = null;
    vi.restoreAllMocks();
  });

  it("redirects /settings/connectors permanently to /settings/skills-mcp preserving scopeMachine", () => {
    const resolved = resolveSettingsRoute(SETTINGS_CONNECTORS_PATH, { scopeMachine: "mac-studio" });
    expect(resolved.kind).toBe("settings");
    if (resolved.kind === "settings") {
      expect(resolved.canonicalPath).toBe(SETTINGS_SKILLS_MCP_PATH);
      expect(resolved.redirected).toBe(true);
      expect(resolved.search.scopeMachine).toBe("mac-studio");
    }
  });

  it("renders Draft-to-Send approval card with Bcc, attachments, and Full Access warning", () => {
    const preview = MOCK_SNAPSHOT.pendingApprovals[0];
    expect(preview).toBeDefined();
    if (!preview) return;
    const decisions: Array<{ id: string; hash: string; approve: boolean }> = [];
    const el = mount(
      <ConnectorApprovalCard
        preview={preview}
        busy={false}
        onDecide={(id, hash, approve) => decisions.push({ id, hash, approve })}
      />,
    );
    expect(el.textContent).toContain("audit@example.com");
    expect(el.textContent).toContain("q4.pdf");
    expect(el.textContent).toContain("Enforced even at Full Access");
    // One borderless recessed tray holds the fields and the body, split by a hairline (no box inside the card).
    const trays = el.querySelectorAll<HTMLElement>("[data-connector-approval-tray]");
    expect(trays).toHaveLength(1);
    expect(trays[0]!.className.split(/\s+/)).not.toContain("border");
    expect(trays[0]!.querySelector("dl")).not.toBeNull();
    const body = trays[0]!.querySelector<HTMLElement>("[data-connector-approval-body]");
    expect(body?.textContent).toBe("Please review the attached summary.");
    expect(body?.className.split(/\s+/)).toContain("border-t");
    const approveBtn = el.querySelector<HTMLButtonElement>("[data-connector-approve-btn=\"cap_send_1\"]");
    expect(approveBtn).not.toBeNull();
    act(() => {
      approveBtn?.click();
    });
    expect(decisions).toEqual([{ id: "cap_send_1", hash: "sha256:111", approve: true }]);
  });

  it("renders an external action and sends only the scopes listed by the host", () => {
    const decisions: Array<{ id: string; approve: boolean; scope: string | undefined }> = [];
    const el = mount(
      <ConnectorApprovalCard
        preview={{
          kind: "external_action",
          approvalId: "cap_external_1",
          approvalHash: "sha256:abc",
          requestId: "request-1",
          connectorId: "slack",
          accountId: "work",
          toolName: "post_message",
          actionClass: "external_send",
          recipientOrTarget: "#ops-alerts",
          argumentsPreview: '{"channel":"#ops-alerts","text":"Deploy complete"}',
          effectivePayloadHash: "sha256:def",
          policyVersion: 1,
          botId: "bot-1",
          allowedScopes: ["once", "standing_grant_exact"],
          reason: "external_send",
          expiresAtMs: 1765679000000,
        }}
        busy={false}
        onDecide={(id, _hash, approve, scope) => decisions.push({ id, approve, scope })}
      />,
    );
    expect(el.textContent).toContain("post_message");
    expect(el.textContent).toContain("slack / work");
    expect(el.textContent).toContain("This action sends something outside GOAT.");
    expect(el.textContent).toContain("Always allow for #ops-alerts");
    expect(el.textContent).not.toContain("Always allow for this bot");
    const details = el.querySelector("details");
    expect(details?.textContent).toContain("Deploy complete");
    const alwaysTarget = Array.from(el.querySelectorAll("button")).find((button) =>
      button.textContent?.includes("Always allow for #ops-alerts"),
    );
    act(() => alwaysTarget?.click());
    const allowOnce = el.querySelector<HTMLButtonElement>(
      "[data-connector-approve-btn='cap_external_1']",
    );
    act(() => allowOnce?.click());
    expect(decisions).toEqual([
      { id: "cap_external_1", approve: true, scope: "standing_grant_exact" },
      { id: "cap_external_1", approve: true, scope: "once" },
    ]);
  });

  it("offers a per-bot standing choice only when the server lists it", () => {
    const decisions: string[] = [];
    const el = mount(
      <ConnectorApprovalCard
        preview={{
          kind: "external_action",
          approvalId: "cap_read_1",
          approvalHash: "sha256:abc",
          requestId: "request-2",
          connectorId: "gmail",
          accountId: "work",
          toolName: "list_messages",
          actionClass: "read_only",
          argumentsPreview: '{"limit":10}',
          effectivePayloadHash: "sha256:def",
          policyVersion: 1,
          botId: "bot-1",
          allowedScopes: ["once", "always_for_this_bot_read_only"],
          reason: "needs_approval",
          expiresAtMs: 1765679000000,
        }}
        busy={false}
        onDecide={(_id, _hash, _approve, scope) => decisions.push(scope ?? "")}
      />,
    );
    const alwaysBot = Array.from(el.querySelectorAll("button")).find(
      (button) => button.textContent === "Always allow for this bot",
    );
    expect(alwaysBot).toBeDefined();
    act(() => alwaysBot?.click());
    expect(decisions).toEqual(["always_for_this_bot_read_only"]);
  });

  it("renders the install preview's tool surface as plain text in a borderless tray", () => {
    const el = mount(
      <ConnectorApprovalCard
        preview={{
          kind: "install_preview",
          approvalId: "cap_install_1",
          approvalHash: "sha256:333",
          connectorId: "linear",
          displayName: "Linear",
          placement: "host",
          serverUrl: "https://mcp.linear.app/sse",
          args: [],
          allowedDomains: ["linear.app"],
          scopes: ["read"],
          requestedAccess: "write",
          allowedAccounts: [],
          readTools: ["list_issues", "get_issue", "search"],
          writeTools: ["create_issue"],
          externalSendTools: ["post_comment"],
          expiresAtMs: 1765679000000,
        } as unknown as ConnectorApprovalPreview}
        busy={false}
        onDecide={() => {}}
      />,
    );
    const tray = el.querySelector<HTMLElement>("[data-connector-approval-tray]");
    expect(tray?.tagName).toBe("DL");
    expect(tray?.className.split(/\s+/)).not.toContain("border");
    const risks = el.querySelector<HTMLElement>("[data-connector-approval-tool-risks]");
    expect(risks?.textContent).toBe("3 read·1 write·1 external send");
    expect(risks?.querySelector('[data-slot="badge"]')).toBeNull();
    expect(risks?.querySelector("[data-connector-approval-external-send]")?.className).toContain(
      "text-warning-foreground",
    );
  });

  it("renders ConnectorsHubSection shell cleanly with machine scope badge and filter tabs", () => {
    const el = mount(
      <ConnectorsHubSection remoteMachineId={null} targetLabel="This Mac" isLive={false} />,
    );
    expect(el.textContent).toContain("This Mac");
    expect(el.querySelector("[data-connectors-add-btn]")).not.toBeNull();
    expect(el.querySelector("[data-connectors-filter=\"all\"]")).not.toBeNull();
    expect(el.querySelector("[data-connectors-filter=\"mcp\"]")).not.toBeNull();
    expect(el.querySelector("[data-connectors-filter=\"channels\"]")).not.toBeNull();
  });

  it("disables mutations and shows read-only notice when viewing a remote machine", () => {
    const el = mount(
      <ConnectorsHubSection remoteMachineId="node-mac-studio" targetLabel="Mac Studio" isLive={true} />,
    );
    expect(el.querySelector("[data-connectors-remote-readonly]")).not.toBeNull();
    const addBtn = el.querySelector<HTMLButtonElement>("[data-connectors-add-btn]");
    expect(addBtn?.disabled).toBe(true);
  });

  it("never lists GitHub as an app to connect, even when an older host still sends it", async () => {
    const builtin = (id: string, displayName: string): ConnectorsSnapshot["catalog"][number] => ({
      id,
      displayName,
      category: "first_party_channel",
      tier: "tier1_mcp",
      availability: "ready",
      authMode: "first_party_channel",
      requiresAppRegistration: false,
      description: displayName + " is built in.",
      transport: "builtin",
      oauthSupported: false,
      byoClientIdSupported: false,
      requiresDraftToSendApproval: false,
      macosOnly: false,
      channelPlatform: id,
    });
    vi.spyOn(globalThis, "fetch").mockImplementation(async () =>
      Response.json({ ...MOCK_SNAPSHOT, catalog: [builtin("github", "GitHub"), builtin("slack", "Slack")] }),
    );
    const opened: string[] = [];
    const el = mount(
      <ConnectorsHubSection
        remoteMachineId={null}
        targetLabel="This Mac"
        isLive={true}
        onOpenChannel={(platform) => opened.push(platform)}
      />,
    );
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    const listed = [...el.querySelectorAll("[data-connector-channel]")].map((row) => row.getAttribute("data-connector-channel"));
    expect(listed).toEqual(["slack", "discord", "telegram"]);
    act(() => el.querySelector<HTMLButtonElement>("[data-connector-channel-open=\"slack\"]")?.click());
    expect(opened).toEqual(["slack"]);

    act(() => el.querySelector<HTMLButtonElement>("[data-connectors-add-btn]")?.click());
    const search = document.querySelector<HTMLInputElement>("[data-connector-catalog-dialog] input");
    expect(search).not.toBeNull();
    const found = (query: string) => {
      act(() => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(search, query);
        search?.dispatchEvent(new Event("input", { bubbles: true }));
      });
      return [...document.querySelectorAll("[data-catalog-entry]")].map((entry) => entry.getAttribute("data-catalog-entry"));
    };
    expect(found("slack")).toEqual(["slack"]);
    expect(found("github")).toEqual([]);
  });

  it("keeps an app's instructions in work while the page is away", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async () => Response.json(MOCK_SNAPSHOT));
    const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
    const show = async () => {
      cleanup?.();
      const el = mount(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ConnectorsHubSection remoteMachineId={null} targetLabel="This Mac" isLive={true} /></HostProvider>);
      await act(async () => { for (let turn = 0; turn < 4; turn += 1) await Promise.resolve(); });
      return el;
    };
    const field = (el: HTMLElement) => el.querySelector<HTMLTextAreaElement>("#conn-inst-gmail");
    let el = await show();
    act(() => [...el.querySelectorAll("button")].find((button) => button.textContent === "Manage")!.click());
    expect(field(el)?.value).toBe("Keep replies brief.");
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(field(el), "Keep replies brief and in Korean.");
      field(el)!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    el = await show();
    expect(field(el)?.value).toBe("Keep replies brief and in Korean.");
    client.close();
  });

  it("keeps an MCP server a person named github, with its brand chip", async () => {
    const own = { ...MOCK_SNAPSHOT.connectors[0], id: "github", displayName: "My GitHub server", origin: "chat_drafted", catalogPresetId: "github" };
    vi.spyOn(globalThis, "fetch").mockImplementation(async () =>
      Response.json({ ...MOCK_SNAPSHOT, connectors: [own] }),
    );
    const el = mount(<ConnectorsHubSection remoteMachineId={null} targetLabel="This Mac" isLive={true} />);
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    const card = el.querySelector("[data-connector-card=\"github\"]");
    expect(card?.textContent).toContain("My GitHub server");
    expect(card?.querySelector("[data-connector-brand-chip=\"github\"] svg")).not.toBeNull();
  });

  it("marks a connector it cannot reach with the warning dot, unlike one that is stopped", async () => {
    const [base] = MOCK_SNAPSHOT.connectors;
    vi.spyOn(globalThis, "fetch").mockImplementation(async () =>
      Response.json({
        ...MOCK_SNAPSHOT,
        connectors: [
          { ...base, id: "away", displayName: "Away", health: "unreachable" },
          { ...base, id: "off", displayName: "Off", enabled: false, onboardingState: "disabled", health: "stopped" },
        ],
      }),
    );
    const el = mount(<ConnectorsHubSection remoteMachineId={null} targetLabel="This Mac" isLive={true} />);
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    const tones = (id: string) =>
      Object.fromEntries(
        [...el.querySelectorAll(`[data-connector-card="${id}"] [data-status-pill]`)].map((pill) => [
          pill.textContent,
          pill.getAttribute("data-status-pill"),
        ]),
      );
    expect(tones("away")).toMatchObject({ Unreachable: "warn" });
    expect(tones("off")).toMatchObject({ Stopped: "muted" });
  });

  it("mounts sidecar slot status for a sidecar-tier connector", async () => {
    const sidecar = MOCK_SNAPSHOT.connectors[0];
    const snapshot = {
      ...MOCK_SNAPSHOT,
      connectors: [{
        ...sidecar,
        id: "local-bot",
        displayName: "Local bot",
        tier: "tier3_sidecar" as const,
        spec: { tierKind: "sidecar" as const, slot_id: "local-bot" },
      }],
    };
    vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(JSON.stringify(snapshot), { status: 200, headers: { "content-type": "application/json" } }),
    );
    const el = mount(<ConnectorsHubSection remoteMachineId={null} targetLabel="This Mac" isLive />);
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(el.querySelector('[data-connector-card="local-bot"]')).not.toBeNull();
    expect(el.querySelector('[data-connector-sidecar="local-bot"]')).not.toBeNull();
  });

  it("never shows this host's sidecar status on another machine's connector card", async () => {
    const sidecar = MOCK_SNAPSHOT.connectors[0];
    const snapshot = {
      ...MOCK_SNAPSHOT,
      connectors: [{
        ...sidecar,
        id: "local-bot",
        displayName: "Local bot",
        tier: "tier3_sidecar" as const,
        spec: { tierKind: "sidecar" as const, slot_id: "local-bot" },
      }],
    };
    vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(JSON.stringify(snapshot), { status: 200, headers: { "content-type": "application/json" } }),
    );
    const el = mount(<ConnectorsHubSection remoteMachineId="studio-mac" targetLabel="Studio Mac" isLive />);
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(el.querySelector('[data-connector-card="local-bot"]')).not.toBeNull();
    expect(el.querySelector("[data-connector-sidecar]")).toBeNull();
  });
});
