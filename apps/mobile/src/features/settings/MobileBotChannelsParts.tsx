// Unified Settings › Channels UI components (Slack, Discord, Telegram) using Uniwind semantic
// tokens only (neutral ink primary CTAs, 44pt touch targets, zero raw colors, zero side-accent bars).
import {
  botChannelLinkCommand,
  redactBotChannelSecrets,
  type ChannelConnectionConfig,
  type ChannelLinkCodeView,
  type ChannelLinkedUserView,
  type ChannelPlatform,
  type Goat2BotChannelOpResult,
  type MobileBotChannelPhoneOp,
} from "@goat2/client/bot-channels";
import { useState } from "react";
import { Linking, Pressable, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";

import { useSafeGT } from "../../i18n/safeGT";
import { tryCopyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { MobileChannelPlatformLogo } from "../goat-bot/MobileBotSvgChips";
import {
  MobileBotBindingsSection,
  MobileByobConfigPanel,
} from "./MobileBotChannelsByobParts";
import {
  botChannelAccessLabel,
  botChannelAttachmentNote,
  botChannelConnectCtaLabel,
  botChannelConnectionTitle,
  botChannelErrorText,
  botChannelModeLabel,
  botChannelPlatformLabel,
  botChannelStatusLabel,
  isBotChannelDeepLinkSafeUrl,
} from "./mobileBotChannels";
import type { MobileBotChannelConnectOutcome } from "./useMobileBotChannels";
import { MobileSlackScopeNotice } from "./MobileSlackParts";

function connectErrorText(
  outcome: Extract<MobileBotChannelConnectOutcome, { ok: false }>,
  gt: ReturnType<typeof useSafeGT>,
): string {
  switch (outcome.errorCode) {
    case "missing_oauth_url":
      return gt("The computer did not return an onboarding URL.");
    case "unsafe_deeplink":
      return gt("Telegram deep-link URL was rejected.");
    case "telegram_open_failed":
      return gt("Couldn't open Telegram on this device.");
    case "browser_open_failed":
      return gt("Couldn't open system browser.");
    case "cancelled":
      return gt("Connection was cancelled.");
    case "missing_connection":
      return gt("The computer finished OAuth without returning the connection.");
    case "host_error":
      return outcome.message;
  }
}

export function ChannelActionButton(props: {
  readonly label: string;
  readonly onPress: () => void;
  readonly primary?: boolean;
  readonly disabled?: boolean;
  readonly accessibilityLabel?: string;
  readonly testID?: string;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={props.accessibilityLabel ?? props.label}
      accessibilityState={{ disabled: props.disabled === true }}
      disabled={props.disabled}
      onPress={props.onPress}
      testID={props.testID}
      className={
        props.primary
          ? "min-h-11 min-w-11 items-center justify-center rounded-full bg-foreground px-4 py-2 active:opacity-80 disabled:opacity-50"
          : "min-h-11 min-w-11 items-center justify-center rounded-full border border-border bg-card px-4 py-2 active:opacity-75 disabled:opacity-50"
      }
    >
      <Text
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

function ChannelFeedback(props: {
  readonly text: string | null;
  readonly error?: boolean;
  readonly testID?: string;
}) {
  if (!props.text) return null;
  return (
    <Text
      accessibilityLiveRegion="polite"
      accessibilityRole={props.error ? "alert" : undefined}
      testID={props.testID}
      className={props.error ? "text-sm text-danger-foreground" : "text-sm text-foreground-muted"}
    >
      {props.text}
    </Text>
  );
}

function ChannelBadgePill(props: {
  readonly label: string;
  readonly testID?: string;
  readonly tone?: "neutral" | "online" | "danger";
}) {
  const textClass =
    props.tone === "online"
      ? "text-xs font-medium text-status-online"
      : props.tone === "danger"
        ? "text-xs font-medium text-danger-foreground"
        : "text-xs font-medium text-foreground-muted";
  return (
    <View
      testID={props.testID}
      className="self-start rounded-full border border-border bg-grouped-card px-2.5 py-0.5"
    >
      <Text className={textClass}>{props.label}</Text>
    </View>
  );
}

function buildPingFeedback(
  platform: ChannelPlatform,
  result: Extract<Goat2BotChannelOpResult, { ok: true }>["result"],
  gt: ReturnType<typeof useSafeGT>,
): { readonly text: string; readonly error: boolean } {
  const name = botChannelPlatformLabel(platform, gt);
  if (result.kind !== "ping") {
    return { text: gt("Ping completed."), error: false };
  }
  if (result.ping.ok) {
    return result.ping.latencyMs !== undefined
      ? {
          text: gt("{platform} answered in {ms} ms.", {
            platform: name,
            ms: result.ping.latencyMs,
          }),
          error: false,
        }
      : { text: gt("{platform} answered.", { platform: name }), error: false };
  }
  return {
    text:
      redactBotChannelSecrets(result.ping.message.trim()) ||
      gt("{platform} did not answer the ping.", { platform: name }),
    error: true,
  };
}

export function MobileBotChannelConnectionCard(props: {
  readonly computer: string;
  readonly config: ChannelConnectionConfig;
  readonly linkedUsers: ReadonlyArray<ChannelLinkedUserView>;
  readonly run: (op: MobileBotChannelPhoneOp) => Promise<Goat2BotChannelOpResult>;
}) {
  const gt = useSafeGT();
  const { config } = props;
  const [busy, setBusy] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<{
    readonly text: string;
    readonly error: boolean;
  } | null>(null);
  const [linkCode, setLinkCode] = useState<ChannelLinkCodeView | null>(null);
  const [copyFeedback, setCopyFeedback] = useState<{
    readonly text: string;
    readonly error: boolean;
  } | null>(null);

  const runAction = (
    name: string,
    op: MobileBotChannelPhoneOp,
    onOk: (result: Extract<Goat2BotChannelOpResult, { ok: true }>["result"]) => {
      readonly text: string;
      readonly error: boolean;
    },
  ) => {
    setBusy(name);
    setFeedback(null);
    void props
      .run(op)
      .then((res) => {
        setFeedback(
          res.ok
            ? onOk(res.result)
            : { text: redactBotChannelSecrets(res.message), error: true },
        );
      })
      .finally(() => setBusy(null));
  };

  const handlePing = () => {
    runAction(
      "ping",
      { op: "test_ping", platform: config.platform, connectionId: config.connectionId },
      (res) => buildPingFeedback(config.platform, res, gt),
    );
  };

  const handleReconnect = () => {
    runAction(
      "reconnect",
      { op: "reconnect", platform: config.platform, connectionId: config.connectionId },
      () => ({ text: gt("Reconnect requested."), error: false }),
    );
  };

  const handleGenerateLinkCode = () => {
    setCopyFeedback(null);
    runAction(
      "link_code",
      { op: "issue_link_code", platform: config.platform, connectionId: config.connectionId },
      (res) => {
        if (res.kind !== "link_code") {
          return { text: gt("The computer did not return a link code."), error: true };
        }
        setLinkCode(res.linkCode);
        return {
          text: gt("Send the link command below to your bot to link this account."),
          error: false,
        };
      },
    );
  };

  const handleCopyCommand = (command: string) => {
    void tryCopyTextWithHaptic(command, { target: gt("Channel link command") }).then((done) => {
      setCopyFeedback(
        done
          ? { text: gt("Copied. Paste it in a message to the bot."), error: false }
          : { text: gt("Couldn't copy the command."), error: true },
      );
    });
  };

  const handleOpenLinkDeepLink = (url: string) => {
    if (!isBotChannelDeepLinkSafeUrl(url)) return;
    void Linking.openURL(url).catch(() => {
      setCopyFeedback({ text: gt("Couldn't open Telegram on this device."), error: true });
    });
  };

  const statusTone =
    config.status === "connected"
      ? "online"
      : config.status === "error"
        ? "danger"
        : "neutral";
  const connError = botChannelErrorText(config.lastError, gt);
  const revokeWarn = config.remoteRevokeWarning?.trim()
    ? redactBotChannelSecrets(config.remoteRevokeWarning.trim())
    : null;
  const working = busy !== null;
  const command = linkCode ? botChannelLinkCommand(linkCode.code) : null;

  return (
    <View
      testID={"channel-connection-" + config.connectionId}
      className="gap-3 rounded-2xl border border-border bg-card px-4 py-4"
    >
      <View className="flex-row flex-wrap items-center justify-between gap-2">
        <View className="min-w-0 flex-1 gap-0.5">
          <Text className="text-base font-medium text-foreground">
            {botChannelConnectionTitle(config, gt)}
          </Text>
          {config.externalScopeId ? (
            <Text className="text-xs text-foreground-muted">{config.externalScopeId}</Text>
          ) : null}
        </View>
        <View className="flex-row flex-wrap gap-1.5">
          <ChannelBadgePill
            label={botChannelModeLabel(config.mode, gt)}
            testID={"channel-mode-" + config.connectionId}
          />
          <ChannelBadgePill
            label={botChannelStatusLabel(config.status, gt)}
            tone={statusTone}
            testID={"channel-status-" + config.connectionId}
          />
        </View>
      </View>

      {config.platform === "slack" ? <MobileSlackScopeNotice report={config.scopeReport} /> : null}
      <Text
        testID={"channel-access-" + config.connectionId}
        className="text-sm text-foreground-muted"
      >
        {botChannelAccessLabel(config, gt)}
      </Text>
      <Text
        testID={"channel-files-" + config.connectionId}
        className="text-xs text-foreground-muted"
      >
        {botChannelAttachmentNote(config, gt)}
      </Text>

      {connError ? (
        <Text
          accessibilityRole="alert"
          testID={"channel-error-" + config.connectionId}
          className="text-sm text-danger-foreground"
        >
          {connError}
        </Text>
      ) : null}
      {revokeWarn ? (
        <Text className="text-sm text-warning-foreground">{revokeWarn}</Text>
      ) : null}

      <View className="flex-row flex-wrap gap-2">
        <ChannelActionButton
          label={busy === "ping" ? gt("Testing...") : gt("Test ping")}
          testID={"channel-ping-" + config.connectionId}
          disabled={working}
          onPress={handlePing}
        />
        <ChannelActionButton
          label={busy === "reconnect" ? gt("Reconnecting...") : gt("Reconnect")}
          testID={"channel-reconnect-" + config.connectionId}
          disabled={working}
          onPress={handleReconnect}
        />
        <ChannelActionButton
          label={busy === "link_code" ? gt("Generating...") : gt("Make link code")}
          testID={"channel-link-code-btn-" + config.connectionId}
          disabled={working}
          onPress={handleGenerateLinkCode}
        />
      </View>

      <ChannelFeedback
        text={feedback?.text ?? null}
        error={feedback?.error === true}
        testID={"channel-feedback-" + config.connectionId}
      />

      {linkCode && command ? (
        <View
          testID={"channel-link-box-" + config.connectionId}
          className="gap-2 rounded-xl border border-border bg-grouped-card px-3 py-3"
        >
          <Text selectable className="text-sm font-medium text-foreground">
            {gt("{command} · expires {expiresAt}", {
              command,
              expiresAt: linkCode.expiresAt,
            })}
          </Text>
          <View className="flex-row flex-wrap gap-2">
            <ChannelActionButton
              primary
              label={gt("Copy \"{command}\"", { command })}
              accessibilityLabel={gt("Copy the link command")}
              testID={"channel-copy-link-" + config.connectionId}
              onPress={() => handleCopyCommand(command)}
            />
            {linkCode.deepLinkUrl && isBotChannelDeepLinkSafeUrl(linkCode.deepLinkUrl) ? (
              <ChannelActionButton
                label={gt("Open in Telegram")}
                testID={"channel-open-telegram-link-" + config.connectionId}
                onPress={() => {
                  if (linkCode.deepLinkUrl) handleOpenLinkDeepLink(linkCode.deepLinkUrl);
                }}
              />
            ) : null}
          </View>
          <ChannelFeedback
            text={copyFeedback?.text ?? null}
            error={copyFeedback?.error === true}
            testID={"channel-copy-feedback-" + config.connectionId}
          />
        </View>
      ) : null}

      <View className="gap-2 pt-1">
        <Text className="text-sm font-medium text-foreground">
          {props.linkedUsers.length === 1
            ? gt("1 linked account")
            : gt("{count} linked accounts", { count: props.linkedUsers.length })}
        </Text>
        {props.linkedUsers.map((user) => (
          <View
            key={user.externalUserId}
            className="flex-row items-center justify-between gap-2"
          >
            <View className="min-w-0 flex-1">
              <Text className="text-sm text-foreground">
                {user.displayName?.trim() || user.externalUserId}
              </Text>
              <Text className="text-xs text-foreground-muted">
                {gt("GOAT account {account}", { account: user.goatAccountId })}
              </Text>
            </View>
            <ChannelActionButton
              label={gt("Unlink")}
              accessibilityLabel={gt("Unlink channel user {user}", {
                user: user.displayName?.trim() || user.externalUserId,
              })}
              testID={"channel-unlink-" + config.connectionId + "-" + user.externalUserId}
              disabled={working}
              onPress={() =>
                runAction(
                  "unlink:" + user.externalUserId,
                  {
                    op: "unlink_user",
                    platform: config.platform,
                    connectionId: config.connectionId,
                    externalUserId: user.externalUserId,
                  },
                  () => ({
                    text: gt("Unlinked {user}.", {
                      user: user.displayName?.trim() || user.externalUserId,
                    }),
                    error: false,
                  }),
                )
              }
            />
          </View>
        ))}
      </View>

      <MobileBotBindingsSection config={config} disabled={working} run={props.run} />
    </View>
  );
}

function platformSubtitle(platform: ChannelPlatform, gt: ReturnType<typeof useSafeGT>): string {
  switch (platform) {
    case "slack":
      return gt("Connect one or more Slack workspaces with 1-Click OAuth.");
    case "discord":
      return gt("Add GOAT to a Discord server with 1-Click OAuth2.");
    case "telegram":
      return gt("Open @trygoat_ai_bot in Telegram to pair a DM or group chat.");
  }
}

export function MobileBotChannelPlatformSection(props: {
  readonly platform: ChannelPlatform;
  readonly computer: string;
  readonly connections: ReadonlyArray<ChannelConnectionConfig>;
  readonly linkedUsersByConnection: Readonly<
    Record<string, ReadonlyArray<ChannelLinkedUserView>>
  >;
  readonly run: (op: MobileBotChannelPhoneOp) => Promise<Goat2BotChannelOpResult>;
  readonly onConnect: (platform: ChannelPlatform) => Promise<MobileBotChannelConnectOutcome>;
  readonly onRefresh: () => void;
}) {
  const gt = useSafeGT();
  const [connecting, setConnecting] = useState(false);
  const [connectFeedback, setConnectFeedback] = useState<{
    readonly text: string;
    readonly error: boolean;
    readonly showRefresh?: boolean;
  } | null>(null);

  const handleConnect = () => {
    setConnecting(true);
    setConnectFeedback(null);
    void props
      .onConnect(props.platform)
      .then((outcome) => {
        if (outcome.ok && outcome.kind === "oauth_completed") {
          setConnectFeedback({
            text: gt("Connected {name}.", {
              name: botChannelConnectionTitle(outcome.connection, gt),
            }),
            error: false,
          });
          return;
        }
        if (outcome.ok && outcome.kind === "telegram_deeplink") {
          setConnectFeedback({
            text: gt(
              "Opened @{bot} in Telegram. Tap Start there, then refresh to see your chat.",
              { bot: outcome.botHandle },
            ),
            error: false,
            showRefresh: true,
          });
          return;
        }
        if (!outcome.ok && outcome.cancelled) {
          setConnectFeedback({ text: gt("Connection was cancelled."), error: false });
          return;
        }
        if (!outcome.ok) {
          setConnectFeedback({ text: connectErrorText(outcome, gt), error: true });
        }
      })
      .finally(() => setConnecting(false));
  };

  return (
    <View
      testID={"channel-platform-" + props.platform}
      className="gap-3 rounded-2xl border border-border bg-grouped-card px-4 py-4"
    >
      <View className="flex-row items-center gap-3">
        <MobileChannelPlatformLogo
          platform={props.platform}
          size={20}
          testID={"channel-logo-" + props.platform}
        />
        <View className="min-w-0 flex-1 gap-0.5">
          <Text className="text-base font-semibold text-foreground">
            {botChannelPlatformLabel(props.platform, gt)}
          </Text>
          <Text className="text-sm text-foreground-muted">
            {platformSubtitle(props.platform, gt)}
          </Text>
        </View>
      </View>
      {props.platform === "discord" ? <Text testID="discord-agent-tools" className="text-foreground-muted">{gt("From your GOAT conversations, the bot can list channels, look up members, read channels and threads, and send messages. Member lists need Server Members Intent; message text needs Message Content Intent (Developer Portal > Bot > Privileged Gateway Intents). People writing in Discord cannot use these tools.")}</Text> : null}

      <View className="flex-row flex-wrap gap-2">
        <ChannelActionButton
          primary
          label={
            connecting
              ? gt("Connecting...")
              : botChannelConnectCtaLabel(props.platform, props.connections.length, gt)
          }
          testID={"channel-connect-" + props.platform}
          disabled={connecting}
          onPress={handleConnect}
        />
        {connectFeedback?.showRefresh ? (
          <ChannelActionButton
            label={gt("Refresh")}
            testID={"channel-refresh-" + props.platform}
            onPress={props.onRefresh}
          />
        ) : null}
      </View>

      <ChannelFeedback
        text={connectFeedback?.text ?? null}
        error={connectFeedback?.error === true}
        testID={"channel-connect-feedback-" + props.platform}
      />

      {props.connections.map((conn) => (
        <MobileBotChannelConnectionCard
          key={conn.connectionId}
          computer={props.computer}
          config={conn}
          linkedUsers={props.linkedUsersByConnection[conn.connectionId] ?? []}
          run={props.run}
        />
      ))}

      <MobileByobConfigPanel
        platform={props.platform}
        connections={props.connections}
        run={props.run}
        onRefresh={props.onRefresh}
      />

      <Text
        testID={"channel-desktop-note-" + props.platform}
        className="text-xs text-foreground-muted"
      >
        {gt(
          "Disconnect and Remove stay in the GOAT desktop app on {computer}: Settings › Channels.",
          { computer: props.computer },
        )}
      </Text>
    </View>
  );
}
