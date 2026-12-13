// Mobile BYOB bot configuration (multi-BYOB add/edit) and per-connection botBindings management.
// Uses Uniwind semantic tokens only (neutral ink primaries, 44pt touch targets, zero raw colors).
import {
  redactBotChannelSecrets,
  type ChannelBotBinding,
  type ChannelConnectionConfig,
  type ChannelPlatform,
  type Goat2BotChannelOpResult,
  type MobileBotChannelPhoneOp,
} from "@goat2/client/bot-channels";
import { useState } from "react";
import { Pressable, TextInput, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { formatSettingsError } from "./components/settingsErrorCopy";

function formatBotChannelError(error: unknown, fallback: string): string {
  const message = error instanceof Error ? error.message : String(error);
  return formatSettingsError(redactBotChannelSecrets(message), fallback);
}

function buildConfigureByobOp(params: {
  readonly platform: ChannelPlatform;
  readonly editingId: string | null;
  readonly botToken: string;
  readonly appToken: string;
  readonly signingSecret: string;
}): MobileBotChannelPhoneOp {
  return {
    op: "configure_byob",
    platform: params.platform,
    ...(params.editingId ? { connectionId: params.editingId } : {}),
    enabled: true,
    credentials: {
      botToken: params.botToken,
      ...(params.platform === "slack" && params.appToken ? { appToken: params.appToken } : {}),
      ...(params.platform === "slack" && params.signingSecret
        ? { signingSecret: params.signingSecret }
        : {}),
      clearCredentials: false,
    },
  };
}

function CompactActionButton(props: {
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

export function MobileBotBindingsSection(props: {
  readonly config: ChannelConnectionConfig;
  readonly disabled: boolean;
  readonly run: (op: MobileBotChannelPhoneOp) => Promise<Goat2BotChannelOpResult>;
}) {
  const gt = useSafeGT();
  const { config } = props;
  const [open, setOpen] = useState(config.botBindings.length > 0);
  const [scopeInput, setScopeInput] = useState("");
  const [botInput, setBotInput] = useState("");
  const [saving, setSaving] = useState(false);
  const [feedback, setFeedback] = useState<{ readonly text: string; readonly error: boolean } | null>(null);

  const saveBindings = async (next: readonly ChannelBotBinding[], successMsg: string) => {
    setSaving(true);
    setFeedback(null);
    const op: MobileBotChannelPhoneOp = {
      op: "update_routing",
      platform: config.platform,
      connectionId: config.connectionId,
      botBindings: [...next],
    };
    try {
      const res = await props.run(op);
      if (res.ok) {
        setFeedback({ text: successMsg, error: false });
      } else {
        setFeedback({ text: redactBotChannelSecrets(res.message), error: true });
      }
      setSaving(false);
    } catch (error) {
      setFeedback({
        text: formatBotChannelError(error, gt("Could not save channel settings.")),
        error: true,
      });
      setSaving(false);
      throw error;
    }
  };

  const handleAdd = () => {
    const scopeId =
      config.platform === "slack" ? scopeInput.trim().toUpperCase() : scopeInput.trim();
    const botId = botInput.trim();
    if (!scopeId || !botId) {
      setFeedback({ text: gt("Enter both a channel/chat ID and a bot ID."), error: true });
      return;
    }
    if (config.botBindings.some((b) => b.scopeId === scopeId)) {
      setFeedback({ text: gt("That channel or chat already has a bot binding."), error: true });
      return;
    }
    const next: readonly ChannelBotBinding[] = [...config.botBindings, { scopeId, botId }];
    setScopeInput("");
    setBotInput("");
    void saveBindings(next, gt("Saved bot binding."));
  };

  const handleRemove = (scopeId: string) => {
    const next = config.botBindings.filter((b) => b.scopeId !== scopeId);
    void saveBindings(next, gt("Removed bot binding."));
  };

  const busy = props.disabled || saving;

  return (
    <View className="gap-2 pt-1">
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ expanded: open }}
        testID={"channel-bindings-toggle-" + config.connectionId}
        onPress={() => setOpen((v) => !v)}
        className="min-h-11 flex-row items-center justify-between"
      >
        <Text className="text-sm font-medium text-foreground">
          {gt("Bot bindings ({count})", { count: config.botBindings.length })}
        </Text>
        <Text className="text-xs text-foreground-muted">{open ? gt("Hide") : gt("Manage")}</Text>
      </Pressable>

      {open ? (
        <View
          testID={"channel-bindings-panel-" + config.connectionId}
          className="gap-2.5 rounded-xl border border-border bg-grouped-card px-3 py-3"
        >
          <Text className="text-xs text-foreground-muted">
            {gt("Route specific channels or chats to a dedicated GOAT bot.")}
          </Text>

          {config.botBindings.map((binding) => (
            <View
              key={binding.scopeId + ":" + binding.botId}
              testID={"channel-binding-row-" + config.connectionId + "-" + binding.scopeId}
              className="flex-row items-center justify-between gap-2"
            >
              <View className="min-w-0 flex-1">
                <Text className="text-sm font-medium text-foreground">
                  {binding.label ? `${binding.label} (${binding.scopeId})` : binding.scopeId}
                </Text>
                <Text className="text-xs text-foreground-muted">{binding.botId}</Text>
              </View>
              <CompactActionButton
                label={gt("Remove")}
                testID={"channel-binding-remove-" + config.connectionId + "-" + binding.scopeId}
                disabled={busy}
                onPress={() => handleRemove(binding.scopeId)}
              />
            </View>
          ))}

          <TextInput
            testID={"channel-binding-scope-" + config.connectionId}
            value={scopeInput}
            onChangeText={(v) => {
              setFeedback(null);
              setScopeInput(v);
            }}
            placeholder={
              config.platform === "slack"
                ? "C0123456789"
                : config.platform === "telegram"
                  ? "-1001234567890"
                  : "123456789012345678"
            }
            autoCapitalize="none"
            autoCorrect={false}
            editable={!busy}
            className="min-h-11 rounded-xl border border-border bg-card px-3 py-2 text-sm text-foreground"
          />
          <TextInput
            testID={"channel-binding-bot-" + config.connectionId}
            value={botInput}
            onChangeText={(v) => {
              setFeedback(null);
              setBotInput(v);
            }}
            placeholder={gt("Bot ID (e.g. main)")}
            autoCapitalize="none"
            autoCorrect={false}
            editable={!busy}
            className="min-h-11 rounded-xl border border-border bg-card px-3 py-2 text-sm text-foreground"
          />
          <View className="flex-row">
            <CompactActionButton
              primary
              label={saving ? gt("Saving...") : gt("Add binding")}
              testID={"channel-binding-add-" + config.connectionId}
              disabled={busy}
              onPress={handleAdd}
            />
          </View>
          {feedback ? (
            <Text
              accessibilityLiveRegion="polite"
              testID={"channel-binding-feedback-" + config.connectionId}
              className={
                feedback.error
                  ? "text-xs text-danger-foreground"
                  : "text-xs text-foreground-muted"
              }
            >
              {feedback.text}
            </Text>
          ) : null}
        </View>
      ) : null}
    </View>
  );
}

export function MobileByobConfigPanel(props: {
  readonly platform: ChannelPlatform;
  readonly connections: ReadonlyArray<ChannelConnectionConfig>;
  readonly run: (op: MobileBotChannelPhoneOp) => Promise<Goat2BotChannelOpResult>;
  readonly onRefresh: () => void;
}) {
  const gt = useSafeGT();
  const byobConnections = props.connections.filter((c) => c.mode === "byob");
  const [open, setOpen] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [botToken, setBotToken] = useState("");
  const [appToken, setAppToken] = useState("");
  const [signingSecret, setSigningSecret] = useState("");
  const [saving, setSaving] = useState(false);
  const [feedback, setFeedback] = useState<{ readonly text: string; readonly error: boolean } | null>(null);

  const handleSave = async () => {
    const trimmedBot = botToken.trim();
    const trimmedApp = appToken.trim();
    const trimmedSecret = signingSecret.trim();
    if (!trimmedBot) {
      setFeedback({ text: gt("Paste a bot token to continue."), error: true });
      return;
    }
    if (props.platform === "slack" && !trimmedApp) {
      setFeedback({ text: gt("Slack BYOB requires both an App token (xapp-) and Bot token (xoxb-)."), error: true });
      return;
    }
    setSaving(true);
    setFeedback(null);
    const op = buildConfigureByobOp({
      platform: props.platform,
      editingId,
      botToken: trimmedBot,
      appToken: trimmedApp,
      signingSecret: trimmedSecret,
    });
    try {
      const res = await props.run(op);
      if (res.ok) {
        setBotToken("");
        setAppToken("");
        setSigningSecret("");
        setEditingId(null);
        setFeedback({ text: gt("Saved custom bot connection."), error: false });
        props.onRefresh();
      } else {
        setFeedback({ text: redactBotChannelSecrets(res.message), error: true });
      }
      setSaving(false);
    } catch (error) {
      setFeedback({
        text: formatBotChannelError(error, gt("Could not save channel settings.")),
        error: true,
      });
      setSaving(false);
      throw error;
    }
  };

  return (
    <View className="gap-2 pt-1">
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ expanded: open }}
        testID={"channel-byob-toggle-" + props.platform}
        onPress={() => setOpen((v) => !v)}
        className="min-h-11 flex-row items-center justify-between"
      >
        <Text className="text-sm font-medium text-foreground">
          {byobConnections.length > 0
            ? gt("Custom BYOB bots ({count})", { count: byobConnections.length })
            : gt("Add custom bot (BYOB)")}
        </Text>
        <Text className="text-xs text-foreground-muted">{open ? gt("Hide") : gt("Configure")}</Text>
      </Pressable>

      {open ? (
        <View
          testID={"channel-byob-panel-" + props.platform}
          className="gap-2.5 rounded-xl border border-border bg-card px-3 py-3"
        >
          {props.platform === "telegram" ? (
            <Text className="text-xs text-foreground-muted">
              {gt(
                "Supports @BotFather tokens and Telegram Bot API 9.6 Managed Bots (getManagedBotToken).",
              )}
            </Text>
          ) : null}

          {byobConnections.length > 0 ? (
            <View className="gap-1.5">
              <View className="flex-row flex-wrap items-center justify-between gap-2">
                <Text className="text-xs font-medium text-foreground-muted">
                  {editingId ? gt("Updating existing BYOB bot") : gt("Adding another custom bot")}
                </Text>
                {editingId ? (
                  <CompactActionButton
                    label={gt("Add another bot")}
                    testID={"channel-byob-add-another-" + props.platform}
                    disabled={saving}
                    onPress={() => {
                      setEditingId(null);
                      setFeedback(null);
                    }}
                  />
                ) : null}
              </View>
              <View className="flex-row flex-wrap gap-1.5">
                {byobConnections.map((conn) => {
                  const selected = editingId === conn.connectionId;
                  return (
                    <CompactActionButton
                      key={conn.connectionId}
                      primary={selected}
                      label={conn.displayName || conn.botHandle || conn.connectionId}
                      testID={"channel-byob-pick-" + conn.connectionId}
                      disabled={saving}
                      onPress={() => {
                        setEditingId(selected ? null : conn.connectionId);
                        setFeedback(null);
                      }}
                    />
                  );
                })}
              </View>
            </View>
          ) : null}

          {props.platform === "slack" ? (
            <TextInput
              testID={"channel-byob-app-token-" + props.platform}
              value={appToken}
              onChangeText={(v) => {
                setFeedback(null);
                setAppToken(v);
              }}
              placeholder="xapp-1-..."
              secureTextEntry
              autoCapitalize="none"
              autoCorrect={false}
              editable={!saving}
              className="min-h-11 rounded-xl border border-border bg-grouped-card px-3 py-2 text-sm text-foreground"
            />
          ) : null}

          <TextInput
            testID={"channel-byob-bot-token-" + props.platform}
            value={botToken}
            onChangeText={(v) => {
              setFeedback(null);
              setBotToken(v);
            }}
            placeholder={
              props.platform === "slack"
                ? "xoxb-..."
                : props.platform === "telegram"
                  ? "123456789:ABCdef..."
                  : gt("Discord bot token")
            }
            secureTextEntry
            autoCapitalize="none"
            autoCorrect={false}
            editable={!saving}
            className="min-h-11 rounded-xl border border-border bg-grouped-card px-3 py-2 text-sm text-foreground"
          />

          {props.platform === "slack" ? (
            <TextInput
              testID={"channel-byob-signing-secret-" + props.platform}
              value={signingSecret}
              onChangeText={(v) => {
                setFeedback(null);
                setSigningSecret(v);
              }}
              placeholder={gt("Signing secret (optional)")}
              secureTextEntry
              autoCapitalize="none"
              autoCorrect={false}
              editable={!saving}
              className="min-h-11 rounded-xl border border-border bg-grouped-card px-3 py-2 text-sm text-foreground"
            />
          ) : null}

          <View className="flex-row">
            <CompactActionButton
              primary
              label={
                saving
                  ? gt("Saving...")
                  : editingId
                    ? gt("Update bot token")
                    : gt("Add custom bot")
              }
              testID={"channel-byob-save-" + props.platform}
              disabled={saving}
              onPress={() => void handleSave()}
            />
          </View>

          {feedback ? (
            <Text
              accessibilityLiveRegion="polite"
              testID={"channel-byob-feedback-" + props.platform}
              className={
                feedback.error
                  ? "text-xs text-danger-foreground"
                  : "text-xs text-foreground-muted"
              }
            >
              {feedback.text}
            </Text>
          ) : null}
        </View>
      ) : null}
    </View>
  );
}
