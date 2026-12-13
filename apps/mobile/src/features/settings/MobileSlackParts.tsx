// Settings › Channels (Slack) on the phone, its parts: the manifest card (Create Slack App opens Slack's prefilled
// create link; Copy Manifest YAML beside it) and the live connection panel (status, Test ping, Reconnect, link code
// with Copy "link CODE", linked accounts with Unlink). Tokens and Disconnect stay in the desktop app: the phone socket
// refuses those ops (phone.rs slack_channel_policy).
import {
  redactSlackSecrets,
  slackLinkCommand,
  slackManifestBundle,
  type Goat2SlackOpResult,
  type SlackConnectionConfig,
  type SlackLinkedUserView,
  type SlackManifestPreset,
  type SlackManifestToolOptIns,
} from "@goat2/client/slack-channel";
import { useState } from "react";
import { Linking, Pressable, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";

import { tryCopyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { mobileSlackErrorText, type MobileSlackPhoneOp } from "./mobileSlackChannel";
import { useSafeGT } from "../../i18n/safeGT";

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

export function MobileSlackScopeNotice({ report }: { readonly report?: SlackConnectionConfig["scopeReport"] | undefined }) {
  const gt = useSafeGT();
  const [open, setOpen] = useState(false);
  if (!report || !report.granted) return <Text testID="slack-scope-unknown" className="text-foreground-muted">{gt("Permissions not checked yet; they show after the connection runs.")}</Text>;
  if (!report.missingRequired.length && !report.missingFeature.length) return <Text testID="slack-scope-complete" className="text-foreground-muted">{gt("All permissions present.")}</Text>;
  const descriptions: Record<string, string> = {
    "users:read": gt("People lookup"), "im:write": gt("Direct messages"),
    "channels:join": gt("Read channels the bot is not in"),
    "chat:write.public": gt("Post without joining"),
    "mpim:read": gt("Group direct messages"), "mpim:history": gt("Group direct messages"),
    "team:read": gt("Workspace name"),
  };
  return <View className="gap-2">
    {report.missingRequired.length ? <Text testID="slack-scope-required" accessibilityRole="alert" className="text-warning-foreground">{gt("Required permissions missing: {scopes}. The bot cannot answer.", { scopes: report.missingRequired.join(", ") })}</Text> : null}
    {report.missingFeature.length ? <View testID="slack-scope-feature"><Text className="text-foreground-muted">{gt("Missing permissions for agent tools:")}</Text>{report.missingFeature.map((scope) => <Text key={scope} className="text-foreground-muted">{scope}{descriptions[scope] ? " · " + descriptions[scope] : ""}</Text>)}</View> : null}
    <Pressable accessibilityRole="button" accessibilityState={{ expanded: open }} onPress={() => setOpen(!open)}><Text className="text-foreground">{gt("How to fix")}</Text></Pressable>
    {open ? <Text className="text-foreground-muted">{gt("Add the scopes under OAuth & Permissions > Bot Token Scopes, or update the app from the manifest shown here. Then reinstall the app to the workspace; Slack asks for approval again.")}</Text> : null}
  </View>;
}

/** Step 1 on the phone: the preset, Create Slack App (Slack's prefilled create link) and Copy Manifest YAML. */
/** `toolOptIns`: the Slack agent tools whose permissions the manifest asks for. */
export function MobileSlackManifestCard(props: { readonly toolOptIns?: SlackManifestToolOptIns | null } = {}) {
  const gt = useSafeGT();
  const presets: ReadonlyArray<{
    readonly id: SlackManifestPreset;
    readonly label: string;
    readonly hint: string;
  }> = [
    {
      id: "recommended",
      label: gt("Recommended"),
      hint: gt("Full agent: DMs, mentions, channel messages, files and reactions."),
    },
    { id: "minimal", label: gt("Minimal"), hint: gt("DMs and mentions only.") },
  ];
  const [preset, setPreset] = useState<SlackManifestPreset>("recommended");
  const [feedback, setFeedback] = useState<{ readonly text: string; readonly error: boolean } | null>(null);
  const bundle = slackManifestBundle(preset, null, props.toolOptIns);
  const open = () => {
    setFeedback(null);
    void Linking.openURL(bundle.createUrl).catch(() =>
      setFeedback({
        text: gt(
          "Couldn't open Slack. Copy the YAML and paste it in Slack › Create New App › From a manifest.",
        ),
        error: true,
      }),
    );
  };
  const copy = () => {
    setFeedback(null);
    void tryCopyTextWithHaptic(bundle.yaml, { target: gt("Slack manifest") }).then((done) =>
      setFeedback(
        done
          ? { text: gt("Copied the manifest YAML."), error: false }
          : { text: gt("Couldn't copy the manifest."), error: true },
      ),
    );
  };
  return (
    <View testID="slack-manifest-card" className="gap-3 rounded-2xl border border-border bg-grouped-card px-4 py-4">
      <Text className="font-medium text-foreground">{gt("Create the Slack app")}</Text>
      <View accessibilityRole="radiogroup" className="flex-row flex-wrap gap-2">
        {presets.map((option) => (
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
      <Text className="text-foreground-muted">{presets.find((p) => p.id === preset)?.hint}</Text>
      <View className="flex-row flex-wrap gap-2">
        <SlackButton
          primary
          label={gt("Create Slack App ↗")}
          accessibilityLabel={gt("Create Slack App (opens Slack)")}
          testID="slack-create-app"
          onPress={open}
        />
        <SlackButton label={gt("Copy Manifest YAML")} testID="slack-copy-yaml" onPress={copy} />
      </View>
      <Feedback text={feedback?.text ?? null} error={feedback?.error === true} testID="slack-manifest-feedback" />
      <View testID="slack-setup-steps" className="gap-1">
        <Text className="text-foreground-muted">
          {gt("1. Create Slack App opens Slack with this manifest. Pick a workspace and choose Create.")}
        </Text>
        <Text className="text-foreground-muted">
          {gt(
            "2. Choose Install to Workspace, then copy the Bot User OAuth Token (xoxb-) from OAuth & Permissions.",
          )}
        </Text>
        <Text className="text-foreground-muted">
          {gt(
            "3. In Basic Information › App-Level Tokens, make a token with connections:write and copy it (xapp-).",
          )}
        </Text>
        <Text className="text-foreground-muted">
          {gt(
            "4. Paste both tokens into the GOAT desktop app (Settings › Channels › Slack) and connect.",
          )}
        </Text>
        <Text className="text-foreground-muted">
          {gt("5. Make a link code and DM the bot \"link CODE\".")}
        </Text>
      </View>
      {bundle.urlTooLong ? (
        <Text className="text-foreground-muted">
          {gt("This link is long and may open without the manifest. Use Copy Manifest YAML instead.")}
        </Text>
      ) : null}
    </View>
  );
}

/** A configured connection on a live host: status, Test ping, Reconnect, link code with copy, linked accounts. */
export function MobileSlackConnectionPanel(props: {
  readonly computer: string;
  readonly config: SlackConnectionConfig;
  readonly linkedUsers: ReadonlyArray<SlackLinkedUserView>;
  readonly run: (op: MobileSlackPhoneOp) => Promise<Goat2SlackOpResult>;
}) {
  const gt = useSafeGT();
  const { config } = props;
  const [busy, setBusy] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<{ readonly text: string; readonly error: boolean } | null>(null);
  const [code, setCode] = useState<{ readonly code: string; readonly expiresAt: string } | null>(null);
  const [copied, setCopied] = useState<{ readonly text: string; readonly error: boolean } | null>(null);
  type Outcome = { readonly text: string; readonly error: boolean };
  const act = (name: string, op: MobileSlackPhoneOp, done: (result: Extract<Goat2SlackOpResult, { ok: true }>) => Outcome) => {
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
        ? ok(
            result.ping.latencyMs !== undefined
              ? gt("Slack answered in {ms} ms.", { ms: result.ping.latencyMs })
              : gt("Slack answered."),
          )
        : {
            text: redactSlackSecrets(
              result.ping?.message?.trim() || gt("Slack did not answer the ping."),
            ),
            error: true,
          },
    );
  const generate = () => {
    setCopied(null);
    act("code", { op: "issue_link_code", connectionId: config.connectionId }, ({ result }) => {
      if (result.linkCode) setCode({ code: result.linkCode.code, expiresAt: result.linkCode.expiresAt });
      return result.linkCode
        ? ok(gt("Send the command below to the bot in a Slack DM."))
        : { text: gt("The computer did not return a code."), error: true };
    });
  };
  const copyCommand = (command: string) => {
    void tryCopyTextWithHaptic(command, { target: gt("Slack link command") }).then((done) =>
      setCopied(
        done
          ? { text: gt("Copied. Paste it in a DM to the bot."), error: false }
          : { text: gt("Couldn't copy the command."), error: true },
      ),
    );
  };
  const error = mobileSlackErrorText(config.lastError, gt);
  const working = busy !== null;
  return (
    <View className="gap-4">
      <View testID="slack-status" className="gap-1 rounded-2xl border border-border bg-grouped-card px-4 py-4">
        {config.teamId ? (
          <Text className="text-foreground">{gt("Workspace {id}", { id: config.teamId })}</Text>
        ) : null}
        {config.botUserId ? (
          <Text className="text-foreground">{gt("Bot {id}", { id: config.botUserId })}</Text>
        ) : null}
        <Text className="text-foreground-muted">
          {props.linkedUsers.length === 1
            ? gt("1 linked account")
            : gt("{count} linked accounts", { count: props.linkedUsers.length })}
        </Text>
        <MobileSlackScopeNotice report={config.scopeReport} />
        {error ? <Text accessibilityRole="alert" className="text-danger-foreground">{error}</Text> : null}
        <View className="flex-row flex-wrap gap-2 pt-2">
          <SlackButton
            label={busy === "ping" ? gt("Testing...") : gt("Test ping")}
            testID="slack-ping"
            disabled={working}
            onPress={ping}
          />
          <SlackButton
            label={busy === "reconnect" ? gt("Reconnecting...") : gt("Reconnect")}
            testID="slack-reconnect"
            disabled={working}
            onPress={() =>
              act("reconnect", { op: "reconnect", connectionId: config.connectionId }, () =>
                ok(gt("Reconnect requested.")),
              )
            }
          />
        </View>
        <Feedback text={feedback?.text ?? null} error={feedback?.error === true} testID="slack-action-feedback" />
        <Text testID="slack-desktop-hint" className="text-foreground-muted">
          {gt(
            "To change the tokens or disconnect Slack, use the GOAT desktop app on {computer}: Settings › Channels › Slack.",
            { computer: props.computer },
          )}
        </Text>
      </View>
      <View testID="slack-link" className="gap-2 rounded-2xl border border-border bg-grouped-card px-4 py-4">
        <Text className="font-medium text-foreground">{gt("Link your Slack account")}</Text>
        <Text className="text-foreground-muted">
          {gt("Make a one-time code, then DM the bot \"link CODE\" from Slack.")}
        </Text>
        <View className="flex-row flex-wrap gap-2">
          <SlackButton
            primary={code === null}
            label={busy === "code" ? gt("Generating...") : gt("Generate link code")}
            testID="slack-generate"
            disabled={working}
            onPress={generate}
          />
          {code ? (
            <SlackButton
              primary
              label={gt("Copy \"{command}\"", { command: slackLinkCommand(code.code) })}
              accessibilityLabel={gt("Copy the link command")}
              testID="slack-copy-link"
              onPress={() => copyCommand(slackLinkCommand(code.code))}
            />
          ) : null}
        </View>
        {code ? (
          <Text testID="slack-link-code" selectable className="text-foreground">
            {gt("{command} · expires {expiresAt}", {
              command: slackLinkCommand(code.code),
              expiresAt: code.expiresAt,
            })}
          </Text>
        ) : null}
        <Feedback text={copied?.text ?? null} error={copied?.error === true} testID="slack-copy-feedback" />
      </View>
      {props.linkedUsers.length > 0 ? (
        <View testID="slack-linked-users" className="gap-2 rounded-2xl border border-border bg-grouped-card px-4 py-4">
          <Text className="font-medium text-foreground">{gt("Linked accounts")}</Text>
          {props.linkedUsers.map((user) => (
            <View key={user.slackUserId} className="flex-row items-center justify-between gap-2">
              <View className="min-w-0 flex-1">
                <Text className="text-foreground">{user.slackUserId}</Text>
                <Text className="text-foreground-muted">
                  {gt("GOAT account {account}", { account: user.goatAccountId })}
                </Text>
              </View>
              <SlackButton
                label={gt("Unlink")}
                accessibilityLabel={gt("Unlink Slack user {user}", { user: user.slackUserId })}
                testID={"slack-unlink-" + user.slackUserId}
                disabled={working}
                onPress={() =>
                  act("unlink", { op: "unlink_user", connectionId: config.connectionId, slackUserId: user.slackUserId }, () =>
                    ok(gt("Unlinked {user}.", { user: user.slackUserId })),
                  )
                }
              />
            </View>
          ))}
        </View>
      ) : null}
    </View>
  );
}

