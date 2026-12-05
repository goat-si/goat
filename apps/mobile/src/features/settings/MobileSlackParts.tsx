// Settings › Channels (Slack) on the phone, its parts: the manifest card (Create Slack App opens Slack's prefilled
// create link; Copy Manifest YAML beside it), token entry with the prefix check and one-tap move, and the live
// connection panel (status, Test ping, Reconnect, Disconnect, link code with Copy "link CODE", linked accounts).
import {
  checkSlackTokenField,
  redactSlackSecrets,
  slackLinkCommand,
  slackManifestBundle,
  swapSlackTokens,
  type Goat2SlackOpResult,
  type SlackChannelOp,
  type SlackConnectionConfig,
  type SlackLinkedUserView,
  type SlackManifestPreset,
  type SlackTokenField,
} from "@goat/client-runtime/goat2/slack-channel";
import { useState } from "react";
import { Linking, Pressable, Text, TextInput, View } from "react-native";

import { tryCopyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import {
  mobileSlackConfigureOp,
  mobileSlackErrorText,
  mobileSlackTokensProblem,
} from "./mobileSlackChannel";

export function SlackButton(props: {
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
          ? "min-h-[44px] justify-center rounded-full bg-foreground px-4"
          : "min-h-[44px] justify-center rounded-full border border-border px-4"
      }
      style={props.disabled ? { opacity: 0.5 } : undefined}
    >
      <Text className={props.primary ? "font-medium text-screen" : "text-foreground"}>{props.label}</Text>
    </Pressable>
  );
}

function Feedback(props: { readonly text: string | null; readonly error?: boolean; readonly testID?: string }) {
  if (!props.text) return null;
  return (
    <Text
      accessibilityLiveRegion="polite"
      accessibilityRole={props.error ? "alert" : undefined}
      testID={props.testID}
      className={props.error ? "text-danger-foreground" : "text-foreground-muted"}
    >
      {props.text}
    </Text>
  );
}

const PRESETS: ReadonlyArray<{ readonly id: SlackManifestPreset; readonly label: string; readonly hint: string }> = [
  { id: "recommended", label: "Recommended", hint: "Full agent: DMs, mentions, channel messages, files and reactions." },
  { id: "minimal", label: "Minimal", hint: "DMs and mentions only." },
];

/** Step 1 on the phone: the preset, Create Slack App (Slack's prefilled create link) and Copy Manifest YAML. */
export function MobileSlackManifestCard() {
  const [preset, setPreset] = useState<SlackManifestPreset>("recommended");
  const [feedback, setFeedback] = useState<{ readonly text: string; readonly error: boolean } | null>(null);
  const bundle = slackManifestBundle(preset);
  const open = () => {
    setFeedback(null);
    void Linking.openURL(bundle.createUrl).catch(() =>
      setFeedback({ text: "Couldn't open Slack. Copy the YAML and paste it in Slack › Create New App › From a manifest.", error: true }),
    );
  };
  const copy = () => {
    setFeedback(null);
    void tryCopyTextWithHaptic(bundle.yaml, { target: "Slack manifest" }).then((done) =>
      setFeedback(done ? { text: "Copied the manifest YAML.", error: false } : { text: "Couldn't copy the manifest.", error: true }),
    );
  };
  return (
    <View testID="slack-manifest-card" className="gap-3 rounded-2xl border border-border bg-grouped-card px-4 py-4">
      <Text className="font-medium text-foreground">Create the Slack app</Text>
      <View accessibilityRole="radiogroup" className="flex-row flex-wrap gap-2">
        {PRESETS.map((option) => (
          <Pressable
            key={option.id}
            accessibilityRole="radio"
            accessibilityState={{ selected: preset === option.id }}
            accessibilityLabel={option.label}
            testID={"slack-preset-" + option.id}
            onPress={() => setPreset(option.id)}
            className={
              preset === option.id
                ? "min-h-[36px] justify-center rounded-full border border-foreground bg-subtle-strong px-3"
                : "min-h-[36px] justify-center rounded-full border border-border px-3"
            }
          >
            <Text className="text-foreground">{option.label}</Text>
          </Pressable>
        ))}
      </View>
      <Text className="text-foreground-muted">{PRESETS.find((p) => p.id === preset)?.hint}</Text>
      <View className="flex-row flex-wrap gap-2">
        <SlackButton primary label="Create Slack App ↗" accessibilityLabel="Create Slack App (opens Slack)" testID="slack-create-app" onPress={open} />
        <SlackButton label="Copy Manifest YAML" testID="slack-copy-yaml" onPress={copy} />
      </View>
      <Feedback text={feedback?.text ?? null} error={feedback?.error === true} testID="slack-manifest-feedback" />
      <View testID="slack-setup-steps" className="gap-1">
        <Text className="text-foreground-muted">1. Create Slack App opens Slack with this manifest. Pick a workspace and choose Create.</Text>
        <Text className="text-foreground-muted">2. Choose Install to Workspace, then copy the Bot User OAuth Token (xoxb-) from OAuth & Permissions.</Text>
        <Text className="text-foreground-muted">3. In Basic Information › App-Level Tokens, make a token with connections:write and copy it (xapp-).</Text>
        <Text className="text-foreground-muted">4. Paste both tokens into GOAT and connect.</Text>
        <Text className="text-foreground-muted">5. Make a link code and DM the bot "link CODE".</Text>
      </View>
      {bundle.urlTooLong ? (
        <Text className="text-foreground-muted">This link is long and may open without the manifest. Use Copy Manifest YAML instead.</Text>
      ) : null}
    </View>
  );
}

function tokenNotice(field: SlackTokenField, value: string): { readonly text: string; readonly swap: boolean } | null {
  const check = checkSlackTokenField(field, value);
  if (check.kind === "swap") {
    return check.belongsIn === "botToken"
      ? { text: "This is a Bot Token (xoxb-). It belongs in the Bot Token field.", swap: true }
      : { text: "This is an App-Level Token (xapp-). It belongs in the App-Level Token field.", swap: true };
  }
  if (check.kind === "wrong_kind") {
    return {
      text: check.found === "user"
        ? "This is a user token (xoxp-). GOAT needs the Bot User OAuth Token (xoxb-)."
        : "GOAT doesn't use this kind of Slack token.",
      swap: false,
    };
  }
  if (check.kind === "invalid" && value.trim().length >= 5) {
    return { text: field === "appToken" ? "App-Level Tokens start with xapp-." : "Bot Tokens start with xoxb-.", swap: false };
  }
  return null;
}

function TokenInput(props: {
  readonly field: SlackTokenField;
  readonly label: string;
  readonly where: string;
  readonly stored: boolean;
  readonly value: string;
  readonly disabled: boolean;
  readonly onChange: (value: string) => void;
  readonly onSwap: () => void;
}) {
  const notice = tokenNotice(props.field, props.value);
  return (
    <View className="gap-1.5">
      <Text className="font-medium text-foreground">{props.label}</Text>
      <Text className="text-foreground-muted">{props.where}</Text>
      <TextInput
        accessibilityLabel={props.label}
        testID={"slack-token-" + props.field}
        value={props.value}
        onChangeText={props.onChange}
        editable={!props.disabled}
        secureTextEntry
        autoCapitalize="none"
        autoCorrect={false}
        placeholder={props.stored ? "Stored. Leave blank to keep it." : props.field === "appToken" ? "xapp-..." : "xoxb-..."}
        className="min-h-[44px] rounded-xl border border-border px-3 text-foreground"
      />
      {notice ? (
        <View testID={"slack-token-check-" + props.field} className="gap-2 rounded-xl border border-border px-3 py-2">
          <Text className="text-foreground">{notice.text}</Text>
          {notice.swap ? (
            <SlackButton label="Move to the right field" testID={"slack-token-swap-" + props.field} disabled={props.disabled} onPress={props.onSwap} />
          ) : null}
        </View>
      ) : null}
    </View>
  );
}

/** Step 2 on the phone, live hosts only: both tokens with the prefix check, then Connect. Tokens are never shown back. */
export function MobileSlackTokenEntry(props: {
  readonly config: SlackConnectionConfig | null;
  readonly run: (op: SlackChannelOp) => Promise<Goat2SlackOpResult>;
}) {
  const [tokens, setTokens] = useState({ appToken: "", botToken: "" });
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<{ readonly text: string; readonly error: boolean } | null>(null);
  const change = (field: SlackTokenField, value: string) => {
    setMessage(null);
    setTokens((current) => ({ ...current, [field]: value }));
  };
  const swap = (field: SlackTokenField) => {
    const next = swapSlackTokens(tokens, field);
    if (!next) return;
    setTokens(next);
    setMessage({ text: next[field].length > 0 ? "Swapped both tokens into their fields." : "Moved the token to its field.", error: false });
  };
  const connect = () => {
    const problem = mobileSlackTokensProblem(props.config, tokens);
    if (problem) {
      setMessage({ text: problem, error: true });
      return;
    }
    setBusy(true);
    setMessage(null);
    void props.run(mobileSlackConfigureOp(props.config, tokens)).then((result) => {
      setBusy(false);
      if (result.ok) setTokens({ appToken: "", botToken: "" });
      else setMessage({ text: redactSlackSecrets(result.message), error: true });
    });
  };
  return (
    <View testID="slack-token-entry" className="gap-3 rounded-2xl border border-border bg-grouped-card px-4 py-4">
      <Text className="font-medium text-foreground">Paste the tokens</Text>
      <TokenInput
        field="botToken" label="Bot Token (xoxb-)" where="Slack › OAuth & Permissions › Bot User OAuth Token, after Install to Workspace."
        stored={props.config?.hasBotToken === true} value={tokens.botToken} disabled={busy}
        onChange={(v) => change("botToken", v)} onSwap={() => swap("botToken")}
      />
      <TokenInput
        field="appToken" label="App-Level Token (xapp-)" where="Slack › Basic Information › App-Level Tokens, with connections:write."
        stored={props.config?.hasAppToken === true} value={tokens.appToken} disabled={busy}
        onChange={(v) => change("appToken", v)} onSwap={() => swap("appToken")}
      />
      <Feedback text={message?.text ?? null} error={message?.error === true} testID="slack-token-message" />
      <View className="flex-row">
        <SlackButton primary label={busy ? "Connecting..." : "Connect Slack"} testID="slack-connect" disabled={busy} onPress={connect} />
      </View>
    </View>
  );
}

/** A configured connection on a live host: status, actions, link code with copy, linked accounts. */
export function MobileSlackConnectionPanel(props: {
  readonly config: SlackConnectionConfig;
  readonly linkedUsers: ReadonlyArray<SlackLinkedUserView>;
  readonly run: (op: SlackChannelOp) => Promise<Goat2SlackOpResult>;
}) {
  const { config } = props;
  const [busy, setBusy] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<{ readonly text: string; readonly error: boolean } | null>(null);
  const [code, setCode] = useState<{ readonly code: string; readonly expiresAt: string } | null>(null);
  const [copied, setCopied] = useState<{ readonly text: string; readonly error: boolean } | null>(null);
  type Outcome = { readonly text: string; readonly error: boolean };
  const act = (name: string, op: SlackChannelOp, done: (result: Extract<Goat2SlackOpResult, { ok: true }>) => Outcome) => {
    setBusy(name);
    setFeedback(null);
    void props.run(op).then((result) => {
      setBusy(null);
      setFeedback(result.ok ? done(result) : { text: redactSlackSecrets(result.message), error: true });
    });
  };
  const ok = (text: string): Outcome => ({ text, error: false });
  const ping = () =>
    act("ping", { op: "test_ping", connectionId: config.connectionId }, ({ result }) =>
      result.ping?.ok
        ? ok(result.ping.latencyMs !== undefined ? "Slack answered in " + String(result.ping.latencyMs) + " ms." : "Slack answered.")
        : { text: redactSlackSecrets(result.ping?.message?.trim() || "Slack did not answer the ping."), error: true },
    );
  const generate = () => {
    setCopied(null);
    act("code", { op: "issue_link_code", connectionId: config.connectionId }, ({ result }) => {
      if (result.linkCode) setCode({ code: result.linkCode.code, expiresAt: result.linkCode.expiresAt });
      return result.linkCode ? ok("Send the command below to the bot in a Slack DM.") : { text: "The computer did not return a code.", error: true };
    });
  };
  const copyCommand = (command: string) => {
    void tryCopyTextWithHaptic(command, { target: "Slack link command" }).then((done) =>
      setCopied(done ? { text: "Copied. Paste it in a DM to the bot.", error: false } : { text: "Couldn't copy the command.", error: true }),
    );
  };
  const error = mobileSlackErrorText(config.lastError);
  const working = busy !== null;
  return (
    <View className="gap-4">
      <View testID="slack-status" className="gap-1 rounded-2xl border border-border bg-grouped-card px-4 py-4">
        {config.teamId ? <Text className="text-foreground">Workspace {config.teamId}</Text> : null}
        {config.botUserId ? <Text className="text-foreground">Bot {config.botUserId}</Text> : null}
        <Text className="text-foreground-muted">
          {props.linkedUsers.length === 1 ? "1 linked account" : String(props.linkedUsers.length) + " linked accounts"}
        </Text>
        {error ? <Text accessibilityRole="alert" className="text-danger-foreground">{error}</Text> : null}
        <View className="flex-row flex-wrap gap-2 pt-2">
          <SlackButton label={busy === "ping" ? "Testing..." : "Test ping"} testID="slack-ping" disabled={working} onPress={ping} />
          <SlackButton
            label={busy === "reconnect" ? "Reconnecting..." : "Reconnect"} testID="slack-reconnect" disabled={working}
            onPress={() => act("reconnect", { op: "reconnect", connectionId: config.connectionId }, () => ok("Reconnect requested."))}
          />
          <SlackButton
            label={busy === "disconnect" ? "Disconnecting..." : "Disconnect"} testID="slack-disconnect"
            disabled={working || (!config.enabled && config.status === "disabled")}
            onPress={() => act("disconnect", { op: "disconnect", connectionId: config.connectionId }, () => ok("Slack is off. Your tokens stay saved."))}
          />
        </View>
        <Feedback text={feedback?.text ?? null} error={feedback?.error === true} testID="slack-action-feedback" />
      </View>
      <View testID="slack-link" className="gap-2 rounded-2xl border border-border bg-grouped-card px-4 py-4">
        <Text className="font-medium text-foreground">Link your Slack account</Text>
        <Text className="text-foreground-muted">Make a one-time code, then DM the bot "link CODE" from Slack.</Text>
        <View className="flex-row flex-wrap gap-2">
          <SlackButton primary={code === null} label={busy === "code" ? "Generating..." : "Generate link code"} testID="slack-generate" disabled={working} onPress={generate} />
          {code ? (
            <SlackButton
              primary label={"Copy \"" + slackLinkCommand(code.code) + "\""} accessibilityLabel="Copy the link command"
              testID="slack-copy-link" onPress={() => copyCommand(slackLinkCommand(code.code))}
            />
          ) : null}
        </View>
        {code ? (
          <Text testID="slack-link-code" selectable className="text-foreground">
            {slackLinkCommand(code.code)} · expires {code.expiresAt}
          </Text>
        ) : null}
        <Feedback text={copied?.text ?? null} error={copied?.error === true} testID="slack-copy-feedback" />
      </View>
      {props.linkedUsers.length > 0 ? (
        <View testID="slack-linked-users" className="gap-2 rounded-2xl border border-border bg-grouped-card px-4 py-4">
          <Text className="font-medium text-foreground">Linked accounts</Text>
          {props.linkedUsers.map((user) => (
            <View key={user.slackUserId} className="flex-row items-center justify-between gap-2">
              <View className="min-w-0 flex-1">
                <Text className="text-foreground">{user.slackUserId}</Text>
                <Text className="text-foreground-muted">GOAT account {user.goatAccountId}</Text>
              </View>
              <SlackButton
                label="Unlink" accessibilityLabel={"Unlink Slack user " + user.slackUserId} testID={"slack-unlink-" + user.slackUserId}
                disabled={working}
                onPress={() =>
                  act("unlink", { op: "unlink_user", connectionId: config.connectionId, slackUserId: user.slackUserId }, () => ok("Unlinked " + user.slackUserId + "."))
                }
              />
            </View>
          ))}
        </View>
      ) : null}
    </View>
  );
}

