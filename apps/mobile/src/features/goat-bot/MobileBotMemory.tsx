import {
  botNotesFailure,
  changeNoteDraft,
  forgetNoteDraft,
  GOAT_BOT_NOTES_COPY,
  GOAT_BOT_NOTES_SHARED_COPY,
  GOAT_BOT_NOTES_TRUNCATED_COPY,
  type GoatBotNoteHeldBack,
  goatBotNoteHeldBackCopy,
  goatBotNoteSourceLabel,
  goatBotNotesHeldBack,
  goatBotNotesView,
  noteDateLabel,
} from "@goat2/client-runtime/goatBot";
import type { BotId, ChannelBotNote, ChannelBotNoteScope, EnvironmentId } from "@goat2/contracts";
import { useEffect, useState } from "react";
import { Pressable, Text, TextInput, View } from "react-native";
import { useSafeGT } from "../../i18n/safeGT";
import { useNowMinuteMs } from "../../lib/clock";
import { tryCopyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { channelEnvironment } from "../../state/channels";
import { useEnvironmentQuery } from "../../state/query";
import { MobileBotPanelEmpty } from "./MobileBotPanelEmpty";
import { MobileBotSvgIcon } from "./MobileBotSvgChips";
import {
  mobileNotePlaces,
  type MobileNoteWording,
  type MobileNoteWordings,
  placeMobileNoteWordings,
} from "./mobileNoteWordings";

/** GOAT Bot's notes, read only; changing or forgetting one is a message the person sends. */
interface MobileBotMemoryProps {
  readonly environmentId: EnvironmentId | null;
  readonly connected: boolean;
  readonly supported: boolean;
  readonly member: boolean;
  readonly botId?: BotId | undefined;
  readonly scoped?: boolean;
  readonly botName?: string;
  /** Fills the chat's message box; false when it was refused and nothing changed. */
  readonly onDraft?: ((text: string) => boolean) | undefined;
  /**
   * New wordings being written; kept by the home so they outlive the sheet closing while the
   * person deals with a message already in the box, and a new read of the file.
   */
  readonly wordings: MobileNoteWordings;
  readonly onWordingChange: (key: string, wording: MobileNoteWording | null) => void;
  /** Changes when the bot answers or a task moves on, which may have changed the notes. */
  readonly refreshKey?: string | undefined;
  /** The notes are on screen in a shown sheet; false reads nothing. */
  readonly active?: boolean;
}

export function MobileBotMemory(props: MobileBotMemoryProps) {
  const gt = useSafeGT();
  if (props.scoped !== true) return <MobileNotesSection {...props} />;
  return (
    <View className="gap-4">
      {props.botId === undefined ? null : (
        <MobileNotesSection
          key={props.botId}
          {...props}
          title={gt("This bot")}
          privateId={props.botId}
        />
      )}
      <MobileNotesSection {...props} title={gt("All bots")} shared />
    </View>
  );
}

function MobileNotesSection(
  props: MobileBotMemoryProps & {
    readonly title?: string;
    readonly privateId?: BotId;
    readonly shared?: boolean;
  },
) {
  const gt = useSafeGT();
  const { environmentId, connected, supported, onDraft, privateId } = props;
  const botName = props.botName ?? "GOAT Bot";
  const readable = environmentId !== null && connected && supported && props.active !== false;
  const notes = useEnvironmentQuery(
    readable
      ? channelEnvironment.listBotNotes({
          environmentId,
          input: privateId === undefined ? {} : { botId: privateId },
        })
      : null,
  );
  const refresh = notes.refresh;
  // Null while there is nothing to read; otherwise the latest answer or task change.
  const trigger = readable ? (props.refreshKey ?? "") : null;
  // oxlint-disable-next-line goat/react-effect-budget -- The notes file lives on the server: read it again when the tab opens and after each answer, since a task may have changed it.
  useEffect(() => {
    if (trigger !== null) refresh();
  }, [trigger, refresh]);
  const failure = notes.cause === null ? null : botNotesFailure(notes.cause, botName);
  const scope = privateId ?? (props.shared ? "all" : "");
  const wordings =
    scope === ""
      ? props.wordings
      : new Map(
          [...props.wordings]
            .filter(([key]) => key.startsWith(scope + ":"))
            .map(([key, value]) => [key.slice(scope.length + 1), value]),
        );
  return (
    <View className="gap-3 py-2">
      {props.title === undefined ? (
        <View className="flex-row items-start gap-2">
          <View className="pt-0.5">
            <MobileBotSvgIcon
              name="book"
              size={16}
              colorClassName="accent-icon-muted"
              testID="bot-memory-icon"
            />
          </View>
          <Text className="flex-1 text-foreground-muted">{GOAT_BOT_NOTES_COPY}</Text>
        </View>
      ) : (
        <View className="flex-row items-center gap-2">
          <MobileBotSvgIcon
            name="book"
            size={16}
            colorClassName="accent-icon"
            testID="bot-memory-icon"
          />
          <Text accessibilityRole="header" className="font-semibold text-foreground">
            {props.title}
          </Text>
        </View>
      )}
      {props.member && props.scoped !== true ? (
        <Text className="text-foreground-muted">{GOAT_BOT_NOTES_SHARED_COPY}</Text>
      ) : null}
      {!connected ? (
        <Text className="text-foreground-muted">
          {gt("Notes are unavailable while {botName} is offline.", { botName })}
        </Text>
      ) : !supported ? (
        <Text className="text-foreground-muted">{gt("Notes need a newer GOAT server.")}</Text>
      ) : failure !== null ? (
        <View className="gap-1">
          <Text className="text-danger-foreground">{failure.message}</Text>
          {failure.retry ? (
            <Pressable
              accessibilityRole="button"
              onPress={refresh}
              className="min-h-[44px] min-w-[44px] items-center justify-center px-2"
            >
              <Text className="text-foreground">{gt("Try again")}</Text>
            </Pressable>
          ) : null}
        </View>
      ) : notes.data === null ? (
        <Text className="text-foreground-muted">{gt("Loading notes…")}</Text>
      ) : (
        <MobileNoteList
          revision={notes.data.revision}
          notes={notes.data.notes}
          truncated={notes.data.truncated}
          onDraft={onDraft}
          scope={props.shared ? "shared" : privateId === undefined ? undefined : "private"}
          wordings={wordings}
          onWordingChange={(key, value) =>
            props.onWordingChange(scope === "" ? key : scope + ":" + key, value)
          }
          botName={botName}
        />
      )}
    </View>
  );
}

function MobileNoteList(props: {
  readonly revision: string | null;
  readonly notes: ReadonlyArray<ChannelBotNote>;
  readonly truncated: boolean;
  readonly scope: ChannelBotNoteScope | undefined;
  readonly onDraft: ((text: string) => boolean) | undefined;
  readonly wordings: MobileNoteWordings;
  readonly onWordingChange: (key: string, wording: MobileNoteWording | null) => void;
  readonly botName: string;
}) {
  const gt = useSafeGT();
  const view = goatBotNotesView({ notes: props.notes, truncated: props.truncated });
  const [showReplaced, setShowReplaced] = useState(false);
  const now = useNowMinuteMs();
  const places = mobileNotePlaces(view.current);
  const { attached, apart } = placeMobileNoteWordings(places, props.revision, props.wordings);
  const heldBack = goatBotNotesHeldBack({ notes: props.notes, truncated: props.truncated });
  // A row draws its hairline only when another row follows, so none sits against the card's edge.
  const divided = (index: number, count: number, more: boolean) =>
    index < count - 1 || more ? NOTE_ROW_DIVIDED : NOTE_ROW;
  const afterCurrent = apart.length > 0 || view.replaced.length > 0;
  return (
    <View className="gap-1">
      {props.truncated ? (
        <Text className="text-foreground-muted">{GOAT_BOT_NOTES_TRUNCATED_COPY}</Text>
      ) : null}
      {view.empty === "none" ? (
        <MobileBotPanelEmpty
          title={gt("No notes yet")}
          next={
            props.scope === "shared"
              ? gt("Ask to “remember for all bots” to save a shared note.")
              : gt("Ask {botName} to remember a standing rule.", { botName: props.botName })
          }
        />
      ) : view.empty === "none_in_window" ? (
        <Text className="text-foreground-muted">
          {gt("No complete note fits in the newest 64 KB of memory.md.")}
        </Text>
      ) : view.empty === "no_current" ? (
        <Text className="text-foreground-muted">{gt("No current notes.")}</Text>
      ) : (
        places.map(({ note, identity, nth, alike }, index) => {
          const held = attached.get(note.index);
          // A wording keeps its key while it stays on its note, and records where it is now.
          const key = held?.key ?? JSON.stringify([identity, props.revision, nth]);
          return (
            <MobileNoteRow
              // An index is a line's place in this read only, so a new read starts every row over.
              key={JSON.stringify([props.revision, note.index])}
              note={note}
              className={divided(index, places.length, afterCurrent)}
              heldBack={heldBack.get(note.index) ?? null}
              botName={props.botName}
              source={goatBotNoteSourceLabel(note.source, { now })}
              onDraft={props.onDraft}
              scope={props.scope}
              wording={held?.kept.wording ?? null}
              onWordingChange={(wording) =>
                props.onWordingChange(
                  key,
                  wording === null
                    ? null
                    : { wording, text: note.text, identity, revision: props.revision, nth, alike },
                )
              }
            />
          );
        })
      )}
      {apart.map(({ key, kept, reason }, index) => (
        <View key={key} className={divided(index, apart.length, view.replaced.length > 0)}>
          <Text className="text-foreground-muted">
            {reason === "gone"
              ? gt("“{text}” changed while you wrote. Your new wording:", { text: kept.text })
              : gt("More than one note reads “{text}”, so this wording is kept here:", {
                  text: kept.text,
                })}
          </Text>
          <Text selectable className="text-foreground">
            {kept.wording}
          </Text>
          <View className="flex-row flex-wrap gap-x-4">
            <Pressable
              accessibilityRole="button"
              onPress={() => void tryCopyTextWithHaptic(kept.wording, { target: "new wording" })}
              className="min-h-[44px] min-w-[44px] items-center justify-center px-2"
            >
              <Text className="text-foreground">{gt("Copy")}</Text>
            </Pressable>
            <Pressable
              accessibilityRole="button"
              onPress={() => props.onWordingChange(key, null)}
              className="min-h-[44px] min-w-[44px] items-center justify-center px-2"
            >
              <Text className="text-foreground">{gt("Discard")}</Text>
            </Pressable>
          </View>
        </View>
      ))}
      {view.replaced.length > 0 ? (
        <Pressable
          accessibilityRole="button"
          accessibilityState={{ expanded: showReplaced }}
          onPress={() => setShowReplaced((value) => !value)}
          className="min-h-[44px] min-w-[44px] justify-center px-2"
        >
          <Text className="text-foreground">
            {showReplaced
              ? gt("Hide replaced notes")
              : gt("Show replaced notes ({count})", { count: view.replaced.length })}
          </Text>
        </Pressable>
      ) : null}
      {showReplaced
        ? view.replaced.map((note, index) => {
            const replacing = view.replacingText(note);
            const source = goatBotNoteSourceLabel(note.source, { now });
            return (
              <View
                key={`${props.revision}:${note.index}`}
                className={divided(index, view.replaced.length, false)}
              >
                <Text className="text-foreground-muted">{noteDateLabel(note)}</Text>
                {source !== null ? <Text className="text-foreground-muted">{source}</Text> : null}
                <Text className="text-foreground-muted">{note.text}</Text>
                <Text className="text-foreground-muted">
                  {replacing === null
                    ? gt("Replaced by a later note")
                    : gt("Replaced by: “{text}”", { text: replacing })}
                </Text>
              </View>
            );
          })
        : null}
    </View>
  );
}

const NOTE_ROW = "gap-1 py-2";
const NOTE_ROW_DIVIDED = "gap-1 border-b border-border py-2";

function MobileNoteRow(props: {
  readonly scope: ChannelBotNoteScope | undefined;
  readonly note: ChannelBotNote;
  /** The row's own classes: with a hairline below when another row follows. */
  readonly className: string;
  /** Why a change or forget request naming this note by its words could act on another note. */
  readonly heldBack: GoatBotNoteHeldBack | null;
  readonly botName: string;
  readonly source: string | null;
  readonly onDraft: ((text: string) => boolean) | undefined;
  readonly wording: string | null;
  readonly onWordingChange: (wording: string | null) => void;
}) {
  const gt = useSafeGT();
  const { note, onDraft, wording } = props;
  const setWording = props.onWordingChange;
  const draft = wording === null ? null : changeNoteDraft(note, wording, props.scope);
  const canAsk = onDraft !== undefined;
  // A forget request names its note by its words too, so it is held back the same way.
  const [forgetting, setForgetting] = useState(false);
  return (
    <View className={props.className}>
      <Text className="text-foreground-muted">{noteDateLabel(note)}</Text>
      {props.source !== null ? <Text className="text-foreground-muted">{props.source}</Text> : null}
      <Text className="text-foreground">{note.text}</Text>
      {note.replaces !== undefined ? (
        <Text className="text-foreground-muted">
          {gt("Replaces: “{text}”", { text: note.replaces })}
        </Text>
      ) : null}
      {wording === null && forgetting && props.heldBack !== null ? (
        <MobileSharedNoteNotice
          message={goatBotNoteHeldBackCopy(props.heldBack, note.text, props.botName)}
          copy={note.text}
          copyTarget="note"
          onDiscard={() => setForgetting(false)}
        />
      ) : wording === null ? (
        <View className="flex-row flex-wrap gap-x-4">
          <Pressable
            accessibilityRole="button"
            disabled={!canAsk}
            onPress={() => setWording(note.text)}
            className="min-h-[44px] min-w-[44px] items-center justify-center px-2"
          >
            <Text className={canAsk ? "text-foreground" : "text-foreground-muted"}>
              {gt("Ask to change")}
            </Text>
          </Pressable>
          <Pressable
            accessibilityRole="button"
            disabled={!canAsk}
            onPress={() =>
              props.heldBack !== null
                ? setForgetting(true)
                : onDraft?.(forgetNoteDraft(note, props.scope))
            }
            className="min-h-[44px] min-w-[44px] items-center justify-center px-2"
          >
            <Text className={canAsk ? "text-foreground" : "text-foreground-muted"}>
              {gt("Ask to forget")}
            </Text>
          </Pressable>
        </View>
      ) : (
        <View className="gap-2">
          <TextInput
            accessibilityLabel={gt("New wording")}
            value={wording}
            onChangeText={setWording}
            multiline
            className="min-h-[44px] rounded-md border border-border px-3 py-2 text-foreground"
          />
          {props.heldBack !== null ? (
            <MobileSharedNoteNotice
              message={goatBotNoteHeldBackCopy(props.heldBack, note.text, props.botName)}
              copy={wording}
              copyTarget="new wording"
              onDiscard={() => setWording(null)}
            />
          ) : (
            <View className="flex-row flex-wrap gap-x-4">
              <Pressable
                accessibilityRole="button"
                disabled={draft === null || !canAsk}
                onPress={() => {
                  if (draft === null) return;
                  // A refused fill keeps the new wording so the person can try again.
                  if (onDraft?.(draft)) setWording(null);
                }}
                className="min-h-[44px] min-w-[44px] items-center justify-center px-2"
              >
                <Text className={draft === null ? "text-foreground-muted" : "text-foreground"}>
                  {gt("Fill message")}
                </Text>
              </Pressable>
              <Pressable
                accessibilityRole="button"
                onPress={() => setWording(null)}
                className="min-h-[44px] min-w-[44px] items-center justify-center px-2"
              >
                <Text className="text-foreground">{gt("Cancel")}</Text>
              </Pressable>
            </View>
          )}
        </View>
      )}
    </View>
  );
}

/** A request naming this note by its words cannot pick it out; keep the words by hand. */
function MobileSharedNoteNotice(props: {
  readonly message: string;
  readonly copy: string;
  readonly copyTarget: string;
  readonly onDiscard: () => void;
}) {
  const gt = useSafeGT();
  return (
    <View className="gap-1">
      <Text className="text-foreground-muted">{props.message}</Text>
      <View className="flex-row flex-wrap gap-x-4">
        <Pressable
          accessibilityRole="button"
          onPress={() => void tryCopyTextWithHaptic(props.copy, { target: props.copyTarget })}
          className="min-h-[44px] min-w-[44px] items-center justify-center px-2"
        >
          <Text className="text-foreground">{gt("Copy")}</Text>
        </Pressable>
        <Pressable
          accessibilityRole="button"
          onPress={props.onDiscard}
          className="min-h-[44px] min-w-[44px] items-center justify-center px-2"
        >
          <Text className="text-foreground">{gt("Discard")}</Text>
        </Pressable>
      </View>
    </View>
  );
}
