// Settings › Connectors on Mobile (iOS & Android, Priority UX).
// Uses Uniwind semantic tokens only (zero raw color classes, 44pt touch targets, safeGT i18n,
// React Compiler clean). Communicates single-hop with the paired host's owner-phone router.
import { CommonActions, useNavigation } from "@react-navigation/native";
import { useState } from "react";
import { Pressable, TextInput, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { ScreenScrollView } from "../../components/ui/ScreenScrollView";
import { useSafeGT } from "../../i18n/safeGT";
import { useEnvironments } from "../../state/environments";
import { SettingsScreen } from "./components/SettingsScreen";
import { MobileConnectorBrandChip } from "./MobileConnectorBrandChip";
import {
  useMobileConnectors,
  type MobileApprovalOrigin,
  type MobileConnectorAccessLevel,
  type MobileConnectorApprovalPreview,
  type MobileConnectorBotSummary,
  type MobileConnectorChannelSummary,
  type MobileConnectorManifestRecord,
  type MobileConnectorsController,
} from "./useMobileConnectors";

function ActionButton(props: {
  readonly label: string;
  readonly onPress: () => void;
  readonly primary?: boolean;
  readonly disabled?: boolean;
  readonly testID?: string;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={props.label}
      accessibilityState={{ disabled: props.disabled === true }}
      disabled={props.disabled}
      onPress={props.onPress}
      testID={props.testID}
      className={
        props.primary
          ? "h-11 max-w-full min-w-11 shrink items-center justify-center overflow-hidden rounded-full bg-foreground px-4 active:opacity-80 disabled:opacity-50"
          : "h-11 max-w-full min-w-11 shrink items-center justify-center overflow-hidden rounded-full border border-border bg-card px-4 active:opacity-75 disabled:opacity-50"
      }
    >
      <Text
        numberOfLines={1}
        ellipsizeMode="tail"
        className={
          props.primary
            ? "text-sm font-medium text-screen"
            : "text-sm font-medium text-foreground"
        }
      >
        {props.label}
      </Text>
    </Pressable>
  );
}

function StatusPill(props: {
  readonly label: string;
  readonly wide?: boolean;
  readonly testID?: string;
}) {
  return (
    <View
      testID={props.testID}
      className={
        props.wide
          ? "h-6 max-w-60 shrink items-center justify-center self-start overflow-hidden rounded-full border border-border bg-screen px-2.5"
          : "h-6 max-w-44 shrink items-center justify-center self-start overflow-hidden rounded-full border border-border bg-screen px-2.5"
      }
    >
      <Text
        numberOfLines={1}
        ellipsizeMode="tail"
        className="text-xs font-medium text-foreground-muted"
      >
        {props.label}
      </Text>
    </View>
  );
}

function OriginLine(props: { readonly origin: MobileApprovalOrigin }) {
  const gt = useSafeGT();
  const { origin } = props;
  const label = origin.botName
    ? gt("Requested by {bot} ({role})", { bot: origin.botName, role: origin.role ?? "subagent" })
    : gt("Requested from thread {thread}", { thread: origin.threadId });
  return <StatusPill label={label} wide testID="mobile-approval-origin" />;
}

function ApprovalCard(props: {
  readonly preview: MobileConnectorApprovalPreview;
  readonly busy: boolean;
  readonly onDecide: (approvalId: string, approvalHash: string, approve: boolean) => void;
}) {
  const gt = useSafeGT();
  const { preview, busy, onDecide } = props;
  if (preview.kind === "draft_to_send") {
    return (
      <View
        testID={`mobile-connector-approval-${preview.approvalId}`}
        className="gap-2.5 rounded-2xl border border-border bg-card p-4"
      >
        <View className="flex-row items-center justify-between gap-2.5">
          <View className="min-w-0 flex-1 flex-row items-center gap-2.5">
            <MobileConnectorBrandChip connectorId={preview.connectorId} size="md" />
            <Text
              numberOfLines={1}
              ellipsizeMode="tail"
              className="min-w-0 flex-1 text-base font-semibold text-foreground"
            >
              {gt("Email Draft-to-Send approval")}
            </Text>
          </View>
          <StatusPill label={gt("Enforced even at Full Access")} wide />
        </View>
        {preview.origin ? (
          <View className="flex-row flex-wrap">
            <OriginLine origin={preview.origin} />
          </View>
        ) : null}
        <Text className="text-xs text-foreground-muted">
          {gt("From")}: {preview.fromLabel}
        </Text>
        <Text className="text-xs text-foreground">
          {gt("To")}: {preview.to.join(", ")}
        </Text>
        {preview.cc.length > 0 ? (
          <Text className="text-xs text-foreground">
            {gt("Cc")}: {preview.cc.join(", ")}
          </Text>
        ) : null}
        {preview.bcc.length > 0 ? (
          <Text testID="mobile-draft-send-bcc" className="text-xs font-medium text-foreground">
            {gt("Bcc")}: {preview.bcc.join(", ")}
          </Text>
        ) : null}
        {preview.attachmentNames.length > 0 ? (
          <Text testID="mobile-draft-send-attachments" className="text-xs text-foreground">
            {gt("Attachments")}: {preview.attachmentNames.join(", ")}
          </Text>
        ) : null}
        <Text className="text-sm font-medium text-foreground">{preview.subject}</Text>
        <Text className="rounded-xl border border-border bg-screen p-3 text-xs text-foreground">
          {preview.bodyPreview}
        </Text>
        <View className="flex-row justify-end gap-2 pt-1">
          <ActionButton
            label={gt("Deny")}
            disabled={busy}
            onPress={() => onDecide(preview.approvalId, preview.approvalHash, false)}
          />
          <ActionButton
            primary
            label={gt("Approve & send")}
            disabled={busy}
            testID={`mobile-connector-approve-${preview.approvalId}`}
            onPress={() => onDecide(preview.approvalId, preview.approvalHash, true)}
          />
        </View>
      </View>
    );
  }

  const commandLine = preview.command
    ? [preview.command, ...(preview.args ?? [])].join(" ")
    : null;
  const readCount = preview.readTools?.length ?? 0;
  const writeCount = preview.writeTools?.length ?? 0;
  const sendCount = preview.externalSendTools?.length ?? 0;

  return (
    <View
      testID={`mobile-connector-approval-${preview.approvalId}`}
      className="gap-2.5 rounded-2xl border border-border bg-card p-4"
    >
      <View className="flex-row items-center justify-between gap-2.5">
        <View className="min-w-0 flex-1 flex-row items-center gap-2.5">
          <MobileConnectorBrandChip connectorId={preview.connectorId} size="md" />
          <Text
            numberOfLines={1}
            ellipsizeMode="tail"
            className="min-w-0 flex-1 text-base font-semibold text-foreground"
          >
            {gt("Approve install: {name}", { name: preview.displayName })}
          </Text>
        </View>
        <StatusPill label={gt("Human approval required")} />
      </View>
      {preview.origin ? (
        <View className="flex-row flex-wrap">
          <OriginLine origin={preview.origin} />
        </View>
      ) : null}
      {preview.serverUrl ? (
        <Text className="text-xs text-foreground-muted">{preview.serverUrl}</Text>
      ) : null}
      {commandLine ? (
        <Text testID="mobile-install-command" className="text-xs text-foreground">
          {gt("Command")}: {commandLine}
        </Text>
      ) : null}
      <Text className="text-xs text-foreground-muted">
        {gt("Domains")}: {preview.allowedDomains.join(", ") || gt("None")}
      </Text>
      {preview.scopes && preview.scopes.length > 0 ? (
        <Text testID="mobile-install-scopes" className="text-xs text-foreground-muted">
          {gt("Scopes")}: {preview.scopes.join(", ")}
        </Text>
      ) : null}
      <Text testID="mobile-install-tools-summary" className="text-xs text-foreground-muted">
        {gt("Tools: {read} read, {write} write, {send} external send", {
          read: String(readCount),
          write: String(writeCount),
          send: String(sendCount),
        })}
      </Text>
      <View className="flex-row justify-end gap-2 pt-1">
        <ActionButton
          label={gt("Deny")}
          disabled={busy}
          onPress={() => onDecide(preview.approvalId, preview.approvalHash, false)}
        />
        <ActionButton
          primary
          label={gt("Approve & install")}
          disabled={busy}
          testID={`mobile-connector-approve-${preview.approvalId}`}
          onPress={() => onDecide(preview.approvalId, preview.approvalHash, true)}
        />
      </View>
    </View>
  );
}

function ConnectorItemCard(props: {
  readonly connector: MobileConnectorManifestRecord;
  readonly selectedBot: MobileConnectorBotSummary | null;
  readonly controller: MobileConnectorsController;
}) {
  const gt = useSafeGT();
  const { connector, selectedBot, controller } = props;
  const [vaultExpanded, setVaultExpanded] = useState(false);
  const [slotName, setSlotName] = useState("oauth_client_id");
  const [secretValue, setSecretValue] = useState("");
  const [secretSaved, setSecretSaved] = useState(false);
  const busy = controller.busyKey !== null;
  const isPending = connector.onboardingState === "pending_approval";
  const oauthSupported = connector.spec.tierKind === "mcp" && connector.spec.oauth_supported === true;
  const effectiveBotAccess: MobileConnectorAccessLevel =
    selectedBot?.connectors?.connectors[connector.id]?.access ??
    selectedBot?.connectors?.defaultAccess ??
    "read_write";

  const statusText =
    connector.onboardingState === "pending_approval"
      ? gt("Pending approval")
      : connector.onboardingState === "needs_auth" || connector.health === "needs_auth"
        ? gt("Needs sign-in")
        : connector.onboardingState === "needs_reconsent"
          ? gt("Needs re-consent")
          : connector.onboardingState === "connected"
            ? gt("Connected")
            : connector.enabled
              ? gt("Active")
              : gt("Disabled");

  return (
    <View
      testID={`mobile-connector-card-${connector.id}`}
      className="gap-3 rounded-2xl border border-border bg-card p-4"
    >
      <View className="flex-row items-center justify-between gap-2.5">
        <View className="min-w-0 flex-1 flex-row items-center gap-2.5">
          <MobileConnectorBrandChip
            connectorId={connector.id}
            presetId={connector.catalogPresetId}
            size="md"
          />
          <View className="min-w-0 flex-1 gap-0.5">
            <Text
              numberOfLines={1}
              ellipsizeMode="tail"
              className="text-base font-semibold text-foreground"
            >
              {connector.displayName}
            </Text>
            {connector.healthDetail ? (
              <Text
                numberOfLines={2}
                ellipsizeMode="tail"
                className="text-xs text-foreground-muted"
              >
                {connector.healthDetail}
              </Text>
            ) : null}
          </View>
        </View>
        <StatusPill label={statusText} testID={`mobile-connector-status-${connector.id}`} />
      </View>

      <View className="flex-row flex-wrap gap-2">
        {connector.onboardingState === "needs_reconsent" ? (
          <ActionButton
            primary
            label={gt("Approve")}
            disabled={busy}
            testID={`mobile-connector-reconsent-${connector.id}`}
            onPress={() =>
              void controller.reconsentConnector(connector.id, connector.surfaceHash ?? "")
            }
          />
        ) : null}
        {oauthSupported ? (
          <ActionButton
            primary={connector.onboardingState === "needs_auth"}
            label={
              connector.onboardingState === "connected" ? gt("Re-authenticate") : gt("Sign in")
            }
            disabled={busy || isPending}
            testID={`mobile-connector-oauth-${connector.id}`}
            onPress={() => void controller.startOAuthLogin(connector.id)}
          />
        ) : null}
        {oauthSupported && connector.onboardingState === "connected" ? (
          <ActionButton
            label={gt("Sign out")}
            disabled={busy || isPending}
            testID={`mobile-connector-oauth-revoke-${connector.id}`}
            onPress={() => void controller.revokeOAuth(connector.id)}
          />
        ) : null}
        <ActionButton
          label={connector.enabled ? gt("Disable") : gt("Enable")}
          disabled={busy || isPending}
          testID={`mobile-connector-toggle-${connector.id}`}
          onPress={() => void controller.toggleConnector(connector.id, !connector.enabled)}
        />
        <ActionButton
          label={vaultExpanded ? gt("Hide secret") : gt("Set secret")}
          disabled={busy}
          onPress={() => setVaultExpanded((v) => !v)}
        />
      </View>

      {selectedBot ? (
        <View className="flex-row flex-wrap items-center gap-1.5">
          <Text className="text-xs text-foreground-muted">
            {gt("{bot} access", { bot: selectedBot.name })}:
          </Text>
          {(["off", "read_only", "read_write"] as const).map((level) => {
            const active = effectiveBotAccess === level;
            const label =
              level === "off"
                ? gt("Off")
                : level === "read_only"
                  ? gt("Read")
                  : gt("Read & Write");
            return (
              <Pressable
                key={level}
                accessibilityRole="radio"
                accessibilityLabel={label}
                accessibilityState={{ selected: active, disabled: busy }}
                disabled={busy}
                testID={`mobile-bot-scope-${connector.id}-${level}`}
                onPress={() =>
                  void controller.setBotScope(selectedBot.botId, connector.id, level)
                }
                className={
                  active
                    ? "h-11 max-w-36 min-w-11 shrink items-center justify-center overflow-hidden rounded-full bg-foreground px-3.5 disabled:opacity-50"
                    : "h-11 max-w-36 min-w-11 shrink items-center justify-center overflow-hidden rounded-full border border-border bg-screen px-3.5 disabled:opacity-50"
                }
              >
                <Text
                  numberOfLines={1}
                  ellipsizeMode="tail"
                  className={
                    active
                      ? "text-xs font-medium text-screen"
                      : "text-xs font-medium text-foreground"
                  }
                >
                  {label}
                </Text>
              </Pressable>
            );
          })}
        </View>
      ) : null}

      {vaultExpanded ? (
        <View className="gap-2 rounded-xl border border-border bg-screen p-3">
          <Text className="text-xs font-medium text-foreground">
            {gt("Write-only vault secret (never shown again)")}
          </Text>
          <TextInput
            value={slotName}
            onChangeText={setSlotName}
            autoCapitalize="none"
            placeholder={gt("Secret slot name")}
            className="min-h-11 rounded-xl border border-border bg-card px-3 text-sm text-foreground"
          />
          <TextInput
            value={secretValue}
            onChangeText={(val) => {
              setSecretValue(val);
              setSecretSaved(false);
            }}
            secureTextEntry
            autoCapitalize="none"
            placeholder={gt("Enter secret value")}
            testID={`mobile-connector-secret-input-${connector.id}`}
            className="min-h-11 rounded-xl border border-border bg-card px-3 text-sm text-foreground"
          />
          <View className="flex-row items-center justify-between gap-2">
            {secretSaved ? (
              <Text className="text-xs text-foreground-muted">{gt("Stored securely.")}</Text>
            ) : (
              <View />
            )}
            <ActionButton
              primary
              label={gt("Save secret")}
              disabled={busy || secretValue.trim().length === 0}
              onPress={() => {
                void controller
                  .saveVaultSecret(connector.id, slotName.trim(), secretValue.trim())
                  .then((ok) => {
                    if (ok) {
                      setSecretValue("");
                      setSecretSaved(true);
                    }
                  });
              }}
            />
          </View>
        </View>
      ) : null}
    </View>
  );
}

export function BuiltInIntegrationsSection(props: {
  readonly channels: readonly MobileConnectorChannelSummary[];
}) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  if (props.channels.length === 0) return null;

  return (
    <View className="gap-2.5" testID="mobile-connectors-builtins">
      <Text className="text-xs font-semibold uppercase tracking-wide text-foreground-muted">
        {gt("Built-in integrations")}
      </Text>
      {props.channels.map((ch) => {
        const isGithub = ch.platform === "github";
        const target = isGithub ? "SettingsEnvironmentSourceControl" : "SettingsChannels";
        return (
          <View
            key={ch.platform}
            testID={`mobile-connector-builtin-${ch.platform}`}
            className="gap-2.5 rounded-2xl border border-border bg-card p-4"
          >
            <View className="flex-row items-center justify-between gap-2.5">
              <View className="min-w-0 flex-1 flex-row items-center gap-2.5">
                <MobileConnectorBrandChip connectorId={ch.platform} size="md" />
                <Text
                  numberOfLines={1}
                  ellipsizeMode="tail"
                  className="min-w-0 flex-1 text-base font-semibold text-foreground"
                >
                  {ch.displayName}
                </Text>
              </View>
              <StatusPill label={gt("Built-in")} />
            </View>
            <View className="flex-row items-center justify-between gap-2.5">
              <StatusPill label={ch.connected ? gt("Connected") : gt("Not connected")} />
              <ActionButton
                label={isGithub ? gt("Open Source Control") : gt("Open Channels")}
                testID={`mobile-connector-builtin-open-${ch.platform}`}
                onPress={() => navigation.dispatch(CommonActions.navigate(target))}
              />
            </View>
          </View>
        );
      })}
    </View>
  );
}

function MobileConnectorsBody(props: { readonly controller: MobileConnectorsController }) {
  const gt = useSafeGT();
  const { controller } = props;
  const { state, busyKey, actionError, refresh } = controller;
  const [selectedBotId, setSelectedBotId] = useState<string | null>(null);
  const [pasteState, setPasteState] = useState("");
  const [pasteCode, setPasteCode] = useState("");
  const [showPasteFallback, setShowPasteFallback] = useState(false);

  if (state.kind === "no_computer") {
    return (
      <Text testID="connectors-notice-no_computer" className="text-sm text-foreground-muted">
        {gt(
          "Pair a computer to manage personal connectors, OAuth sign-in, and standing grants.",
        )}
      </Text>
    );
  }
  if (state.kind === "loading") {
    return (
      <Text testID="connectors-loading" className="text-sm text-foreground-muted">
        {gt("Loading connectors...")}
      </Text>
    );
  }
  if (state.kind === "error") {
    return (
      <View className="gap-3">
        <Text testID="connectors-notice-error" className="text-sm text-foreground-muted">
          {state.message}
        </Text>
        <View className="flex-row">
          <ActionButton label={gt("Try again")} testID="connectors-retry" onPress={refresh} />
        </View>
      </View>
    );
  }

  const { snapshot, bots } = state;
  const selectedBot = bots.find((b) => b.botId === selectedBotId) ?? bots[0] ?? null;

  return (
    <View className="gap-4">
      {bots.length > 1 ? (
        <View className="gap-2" testID="mobile-connectors-bot-picker">
          <Text className="text-xs font-semibold uppercase tracking-wide text-foreground-muted">
            {gt("Bot connector scope")}
          </Text>
          <View className="flex-row flex-wrap gap-2">
            {bots.map((bot) => {
              const active = selectedBot?.botId === bot.botId;
              return (
                <ActionButton
                  key={bot.botId}
                  primary={active}
                  label={bot.name}
                  testID={`mobile-connectors-bot-${bot.botId}`}
                  onPress={() => setSelectedBotId(bot.botId)}
                />
              );
            })}
          </View>
        </View>
      ) : null}
      {actionError ? (
        <View className="rounded-xl border border-border bg-card p-3">
          <Text testID="connectors-action-error" className="text-xs text-foreground">
            {actionError}
          </Text>
        </View>
      ) : null}

      {snapshot.pendingApprovals.length > 0 ? (
        <View className="gap-2.5" testID="mobile-connectors-approvals">
          <Text className="text-xs font-semibold uppercase tracking-wide text-foreground-muted">
            {gt("Pending owner approvals")}
          </Text>
          {snapshot.pendingApprovals.map((preview) => (
            <ApprovalCard
              key={preview.approvalId}
              preview={preview}
              busy={busyKey !== null}
              onDecide={(approvalId, approvalHash, approve) =>
                void controller.decideApproval({ approvalId, approvalHash, approve })
              }
            />
          ))}
        </View>
      ) : null}

      <View className="gap-2.5" testID="mobile-connectors-list">
        <View className="flex-row items-center justify-between">
          <Text className="text-xs font-semibold uppercase tracking-wide text-foreground-muted">
            {gt("Installed connectors")} ({snapshot.connectors.length})
          </Text>
          <ActionButton label={gt("Refresh")} disabled={busyKey !== null} onPress={refresh} />
        </View>
        {snapshot.connectors.length === 0 ? (
          <View className="rounded-2xl border border-border bg-card p-4">
            <Text className="text-sm text-foreground-muted">
              {gt(
                "No connectors installed on this computer yet. Add official MCP or Google Workspace connectors from GOAT Desktop.",
              )}
            </Text>
          </View>
        ) : (
          snapshot.connectors.map((connector) => (
            <ConnectorItemCard
              key={connector.id}
              connector={connector}
              selectedBot={selectedBot}
              controller={controller}
            />
          ))
        )}
      </View>

      {snapshot.channels && snapshot.channels.length > 0 ? (
        <BuiltInIntegrationsSection channels={snapshot.channels} />
      ) : null}

      {snapshot.standingGrants.length > 0 ? (
        <View className="gap-2.5" testID="mobile-connectors-standing-grants">
          <Text className="text-xs font-semibold uppercase tracking-wide text-foreground-muted">
            {gt("Standing grants")}
          </Text>
          {snapshot.standingGrants.map((grant) => (
            <View
              key={grant.grantId}
              className="flex-row items-center justify-between gap-2.5 rounded-2xl border border-border bg-card p-3"
            >
              <View className="min-w-0 flex-1 flex-row items-center gap-2.5">
                <MobileConnectorBrandChip connectorId={grant.connectorId} size="sm" />
                <View className="min-w-0 flex-1 gap-0.5">
                  <Text
                    numberOfLines={1}
                    ellipsizeMode="tail"
                    className="text-sm font-medium text-foreground"
                  >
                    {grant.connectorId} · {grant.action}
                  </Text>
                  <Text
                    numberOfLines={1}
                    ellipsizeMode="tail"
                    className="text-xs text-foreground-muted"
                  >
                    {grant.accountId} → {grant.recipientOrTarget}
                  </Text>
                </View>
              </View>
              <ActionButton
                label={gt("Revoke")}
                disabled={busyKey !== null}
                testID={`mobile-revoke-grant-${grant.grantId}`}
                onPress={() => void controller.revokeGrant(grant.grantId)}
              />
            </View>
          ))}
        </View>
      ) : null}

      <View className="gap-2 rounded-2xl border border-border bg-card p-4">
        <View className="flex-row items-center justify-between gap-2">
          <Text className="text-sm font-medium text-foreground">
            {gt("Manual OAuth callback fallback")}
          </Text>
          <ActionButton
            label={showPasteFallback ? gt("Hide") : gt("Open")}
            onPress={() => setShowPasteFallback((v) => !v)}
          />
        </View>
        {showPasteFallback ? (
          <View className="gap-2 pt-1">
            <TextInput
              value={pasteState}
              onChangeText={setPasteState}
              autoCapitalize="none"
              placeholder={gt("OAuth state")}
              className="min-h-11 rounded-xl border border-border bg-screen px-3 text-sm text-foreground"
            />
            <TextInput
              value={pasteCode}
              onChangeText={setPasteCode}
              autoCapitalize="none"
              placeholder={gt("Authorization code")}
              className="min-h-11 rounded-xl border border-border bg-screen px-3 text-sm text-foreground"
            />
            <ActionButton
              primary
              label={gt("Complete sign-in")}
              disabled={busyKey !== null || !pasteState.trim() || !pasteCode.trim()}
              onPress={() => {
                void controller.completeOAuthPaste(pasteState, pasteCode).then((ok) => {
                  if (ok) {
                    setPasteState("");
                    setPasteCode("");
                    setShowPasteFallback(false);
                  }
                });
              }}
            />
          </View>
        ) : null}
      </View>
    </View>
  );
}

export function SettingsConnectorsRouteScreen() {
  const gt = useSafeGT();
  const { environments } = useEnvironments();
  const selected =
    environments.find((env) => env.connection.phase === "connected") ?? environments[0] ?? null;
  const controller = useMobileConnectors(selected?.environmentId ?? null);
  return (
    <SettingsScreen title={gt("Connectors")}>
      <ScreenScrollView
        contentInsetAdjustmentBehavior="automatic"
        contentContainerClassName="gap-4 px-5 pt-4 pb-8"
      >
        <MobileConnectorsBody key={selected?.environmentId ?? "none"} controller={controller} />
      </ScreenScrollView>
    </SettingsScreen>
  );
}
