import { useRef } from "react";
import { Pressable, ScrollView, Text, TextInput, View } from "react-native";
import type { BoardMemberRow } from "../../connection/board-core";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useResolveClassNames } from "uniwind";
import { useSafeGT } from "../../i18n/safeGT";
import { uuidv4 } from "../../lib/uuid";
import type { MobileBoardController } from "./useMobileBoard";
import { memberDisplay } from "./boardPresentation";
import {
  beginSteerSend,
  editSteerDraft,
  finishSteerSend,
  nextSteerAttempt,
  pickSteerTarget,
  steerDraft,
  steerRecipient,
  type BoardSteerState,
} from "./boardSteerDraft";

// A clear and retype is a new draft even if its text matches the in-flight message.
type SteerState = BoardSteerState & { readonly editedWhileSending?: boolean };

function editDraft(state: SteerState, memberId: string, value: string): SteerState {
  if (state.drafts[memberId] === value) return state;
  const failed = { ...state.failed };
  delete failed[memberId];
  return {
    ...editSteerDraft(state, memberId, value),
    failed,
    editedWhileSending: state.editedWhileSending || state.pending?.memberId === memberId,
  };
}

export function MobileBoardSteer({
  members,
  controller,
  disabled,
  state,
  update,
  titles,
}: {
  readonly members: ReadonlyArray<BoardMemberRow>;
  readonly controller: MobileBoardController;
  readonly disabled: boolean;
  /** Kept by the host per board, so it outlives the sheet and late answers still reach it. */
  readonly state: SteerState;
  readonly update: (change: (state: SteerState) => SteerState) => void;
  readonly titles?: Readonly<Record<string, string>>;
}) {
  const gt = useSafeGT();
  const placeholderStyle = useResolveClassNames("text-foreground-muted");
  // Two taps in one frame both see the last render's state; this ref closes that gap.
  const sendingRef = useRef(false);
  const active = members.filter((member) => member.active);
  const activeIds = active.map((member) => member.memberId);
  const recipient = steerRecipient(state, activeIds);
  const draft = steerDraft(state, recipient);
  const nameOf = (memberId: string) =>
    memberDisplay(
      memberId,
      titles?.[members.find((member) => member.memberId === memberId)?.threadKey ?? ""],
    );
  const selectedId = recipient.kind === "member" ? recipient.memberId : null;
  const sending = state.pending !== null;
  const blocked = disabled || state.held || sending || selectedId === null || !draft.trim();
  const send = () => {
    if (sendingRef.current || disabled || state.held || selectedId === null) return;
    const attempt = nextSteerAttempt(state, selectedId, draft, uuidv4);
    if (!attempt) return;
    sendingRef.current = true;
    update((current) => beginSteerSend(current, attempt));
    void controller
      .post({
        kind: "instruction",
        text: attempt.text,
        to: [attempt.memberId],
        clientRequestId: attempt.clientRequestId,
      })
      .then(
        (result) => result.ok,
        () => false,
      )
      .then((ok) => {
        sendingRef.current = false;
        update((current) =>
          current.editedWhileSending
            ? { ...current, pending: null, editedWhileSending: false }
            : finishSteerSend(current, attempt, ok),
        );
      });
  };
  return (
    <View className="mx-4 mb-4 gap-2 rounded-lg border border-border bg-card p-4">
      <Text className="text-xs font-medium text-foreground-muted">{gt("Quick steer")}</Text>
      <ScrollView horizontal contentContainerClassName="flex-row gap-2">
        {active.map((member) => (
          <Pressable
            key={member.memberId}
            className={
              selectedId === member.memberId
                ? "min-h-11 min-w-11 justify-center rounded-full border border-foreground/30 bg-secondary px-3"
                : "min-h-11 min-w-11 justify-center rounded-full border border-border px-3"
            }
            accessibilityRole="button"
            accessibilityState={{ selected: selectedId === member.memberId }}
            onPress={() => update((current) => {
              // The explicit replacement choice only applies to unsent drafts. An attempted
              // post may already have reached its original recipient.
              const from = current.target;
              if (from !== null && (current.pending?.memberId === from || current.failed[from])) {
                return { ...current, target: member.memberId };
              }
              return pickSteerTarget(current, member.memberId, activeIds);
            })}
          >
            <Text className="text-foreground">
              {memberDisplay(member.memberId, titles?.[member.threadKey])}
            </Text>
          </Pressable>
        ))}
      </ScrollView>
      {recipient.kind === "departed" ? (
        <Text accessibilityLiveRegion="polite" className="text-xs text-foreground-muted">
          {gt("{name} is no longer on this board. Choose who should get this message.", {
            name: nameOf(recipient.memberId),
          })}
        </Text>
      ) : null}
      <View className="flex-row items-center gap-2">
        <TextInput
          key={recipient.kind === "none" ? null : recipient.memberId}
          editable={!disabled && recipient.kind !== "none"}
          value={draft}
          onChangeText={(value) => {
            if (recipient.kind !== "none") update((current) => editDraft(current, recipient.memberId, value));
          }}
          placeholder={gt("What should change?")}
          placeholderTextColor={placeholderStyle.color}
          returnKeyType="send"
          onSubmitEditing={send}
          accessibilityLabel={gt("Send guidance to {name}", {
            name: recipient.kind === "none" ? "" : nameOf(recipient.memberId),
          })}
          className="min-h-11 flex-1 rounded-lg border border-border px-3 text-foreground"
        />
        <Pressable
          accessibilityRole="button"
          disabled={blocked}
          accessibilityState={{ disabled: blocked, busy: sending }}
          className={blocked ? "min-h-11 min-w-11 justify-center opacity-50" : "min-h-11 min-w-11 justify-center"}
          onPress={send}
        >
          <Text className="text-foreground">{sending ? gt("Sending...") : gt("Send")}</Text>
        </Pressable>
      </View>
      <Pressable
        className="min-h-11 min-w-11 self-start justify-center rounded-lg border border-border px-3"
        accessibilityRole="button"
        onPress={() => update((current) => ({ ...current, held: !current.held }))}
      >
        <Text className="text-foreground">{state.held ? gt("Resume") : gt("Hold")}</Text>
      </Pressable>
      {state.held ? (
        <View className="flex-row items-center gap-2">
          <SymbolView
            name="pause"
            size={14}
            tintColorClassName="accent-icon-muted"
          />
          <Text className="text-xs text-foreground-muted">
            {gt("Sending is on hold. Your draft is saved.")}
          </Text>
        </View>
      ) : null}
      {selectedId !== null && state.failed[selectedId] !== undefined && !sending ? (
        <Pressable
          accessibilityRole="button"
          className="min-h-11 min-w-11 justify-center"
          onPress={send}
        >
          <Text className="text-foreground">{gt("Try again")}</Text>
        </Pressable>
      ) : null}
    </View>
  );
}
