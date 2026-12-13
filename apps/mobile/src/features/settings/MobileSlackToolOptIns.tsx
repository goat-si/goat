// Settings › Channels (Slack) on the phone: the Slack agent tools beyond the connected defaults. Member lookup,
// channel history (only allowlisted channels) and search each need their own Slack permission. The phone saves them
// with the token-free set_tool_opt_ins op; the search user token stays in the desktop app (phone.rs refuses
// configure), so the phone only says whether one is saved. The manifest card follows the tools turned on here.
import type { SlackConnectionConfig, SlackToolOptIns, Goat2SlackOpResult } from "@goat2/client/slack-channel";
import { useState } from "react";
import { Pressable, TextInput, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";

import { useSafeGT } from "../../i18n/safeGT";
import { MobileSlackManifestCard, SlackButton } from "./MobileSlackParts";
import type { MobileSlackPhoneOp } from "./mobileSlackChannel";

const NO_OPT_INS: SlackToolOptIns = { members: false, history: false, historyChannelIds: [], search: false };
const CHANNEL_ID = /^[CG][A-Z0-9]{8,31}$/;

function ToolSwitch(props: {
  readonly label: string;
  readonly hint: string;
  readonly on: boolean;
  readonly disabled: boolean;
  readonly testID: string;
  readonly onChange: (on: boolean) => void;
}) {
  return (
    <Pressable
      accessibilityRole="switch"
      accessibilityLabel={props.label}
      accessibilityState={{ checked: props.on, disabled: props.disabled }}
      disabled={props.disabled}
      testID={props.testID}
      onPress={() => props.onChange(!props.on)}
      className="min-h-[44px] flex-row items-center justify-between gap-3"
    >
      <View className="flex-1 gap-1">
        <Text className="font-medium text-foreground">{props.label}</Text>
        <Text className="text-foreground-muted">{props.hint}</Text>
      </View>
      <View className={props.on ? "h-6 w-10 items-end justify-center rounded-full bg-foreground px-0.5" : "h-6 w-10 items-start justify-center rounded-full bg-subtle-strong px-0.5"}>
        <View className="h-5 w-5 rounded-full bg-screen" />
      </View>
    </Pressable>
  );
}

export function MobileSlackToolOptInsCard(props: {
  readonly config: SlackConnectionConfig;
  readonly run: (op: MobileSlackPhoneOp) => Promise<Goat2SlackOpResult>;
}) {
  const gt = useSafeGT();
  const saved = props.config.toolOptIns ?? NO_OPT_INS;
  const [draft, setDraft] = useState<SlackToolOptIns>(saved);
  const [channel, setChannel] = useState("");
  const [busy, setBusy] = useState(false);
  const [feedback, setFeedback] = useState<{ readonly text: string; readonly error: boolean } | null>(null);
  const [manifestOpen, setManifestOpen] = useState(false);
  const dirty = JSON.stringify(draft) !== JSON.stringify(saved);
  const addChannel = () => {
    const id = channel.trim().toUpperCase();
    if (!CHANNEL_ID.test(id)) {
      setFeedback({ text: gt("Use a Slack channel ID that starts with C or G."), error: true });
      return;
    }
    setFeedback(null);
    setChannel("");
    if (!draft.historyChannelIds.includes(id)) setDraft({ ...draft, historyChannelIds: [...draft.historyChannelIds, id] });
  };
  const save = () => {
    setBusy(true);
    setFeedback(null);
    void props
      .run({ op: "set_tool_opt_ins", connectionId: props.config.connectionId, toolOptIns: draft })
      .then((result) =>
        setFeedback(result.ok ? { text: gt("Agent tools saved."), error: false } : { text: result.message, error: true }),
      )
      .finally(() => setBusy(false));
  };
  return (
    <View testID="slack-tool-opt-ins" className="gap-3 rounded-2xl border border-border bg-grouped-card px-4 py-4">
      <Text className="font-medium text-foreground">{gt("Agent tools")}</Text>
      <Text className="text-foreground-muted">
        {gt("These switches apply to people writing to the bot in Slack. Your GOAT conversations can use these tools; search still needs its opt-in and your user token.")}
      </Text>
      <ToolSwitch
        label={gt("Member lookup")}
        hint={gt("Let people in Slack look up members.")}
        on={draft.members} disabled={busy} testID="slack-tool-members"
        onChange={(on) => setDraft({ ...draft, members: on })}
      />
      <ToolSwitch
        label={gt("Channel history")}
        hint={gt("Let people in Slack read the channels you allow.")}
        on={draft.history} disabled={busy} testID="slack-tool-history"
        onChange={(on) => setDraft({ ...draft, history: on })}
      />
      {draft.history ? (
        <View testID="slack-history-channels" className="gap-2">
          {draft.historyChannelIds.length === 0 ? (
            <Text className="text-foreground">{gt("Add at least one channel. History stays off until a channel is allowed.")}</Text>
          ) : (
            draft.historyChannelIds.map((id) => (
              <View key={id} className="flex-row items-center justify-between gap-2">
                <Text testID={"slack-history-channel-" + id} className="text-foreground">{id}</Text>
                <SlackButton
                  label={gt("Remove")} disabled={busy} testID={"slack-history-remove-" + id}
                  accessibilityLabel={gt("Remove {channel} from channel history", { channel: id })}
                  onPress={() => setDraft({ ...draft, historyChannelIds: draft.historyChannelIds.filter((c) => c !== id) })}
                />
              </View>
            ))
          )}
          <View className="flex-row items-center gap-2">
            <TextInput
              accessibilityLabel={gt("Add a channel ID for history")} testID="slack-history-input" value={channel}
              autoCapitalize="characters" autoCorrect={false} onChangeText={setChannel}
              className="min-h-[44px] flex-1 rounded-xl border border-border px-3 text-foreground"
            />
            <SlackButton label={gt("Add")} disabled={busy || channel.trim() === ""} testID="slack-history-add" onPress={addChannel} />
          </View>
        </View>
      ) : null}
      <ToolSwitch
        label={gt("Search")}
        hint={gt("Allow Slack search. This switch and your user token are required in your GOAT conversations too.")}
        on={draft.search} disabled={busy} testID="slack-tool-search"
        onChange={(on) => setDraft({ ...draft, search: on })}
      />
      {draft.search ? (
        <Text testID="slack-search-token-note" className="text-foreground-muted">
          {props.config.hasUserToken === true
            ? gt("A user token is saved on the computer.")
            : gt("Search needs a user token. Add it in the GOAT desktop app: Settings › Channels › Slack.")}
        </Text>
      ) : null}
      <Text className="text-foreground-muted">
        {gt("New permissions work after you add them to your Slack app and reinstall it. The manifest includes the tools turned on above.")}
      </Text>
      <View className="flex-row">
        <SlackButton primary label={busy ? gt("Saving...") : gt("Save tools")} disabled={busy || !dirty} testID="slack-tools-save" onPress={save} />
      </View>
      {feedback ? (
        <Text testID="slack-tools-feedback" accessibilityRole={feedback.error ? "alert" : undefined} className={feedback.error ? "text-danger-foreground" : "text-foreground-muted"}>
          {feedback.text}
        </Text>
      ) : null}
      <View className="flex-row">
        <SlackButton
          label={manifestOpen ? gt("Hide the Slack app manifest") : gt("Show the Slack app manifest with these permissions")}
          testID="slack-tools-manifest-toggle" onPress={() => setManifestOpen((open) => !open)}
        />
      </View>
      {manifestOpen ? <MobileSlackManifestCard toolOptIns={draft} /> : null}
    </View>
  );
}
