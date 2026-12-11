import { useSafeGT } from "../../i18n/safeGT";
import { MobileMemoryMoveControl } from "./MemoryMoveControl";
import { RegistryContext, useAtomValue } from "@effect/atom-react";
import type {
  EnvironmentId,
  MemoryForgetInput,
  MemoryId,
  MemoryItem,
  MemorySpaceId,
  ScopedThreadRef,
} from "@goat2/contracts";
import {
  memoryForgetRequest,
  memorySelectionPreview,
  memoryMoveCandidate,
  memoryMoveCandidateCurrent,
  type MemoryMoveCandidate,
} from "@goat2/client-runtime/memory-browsing";
import {
  memoryHiddenSelectionLabel,
  MEMORY_FORGET_SELECTION_LIMIT,
} from "@goat2/client/memory-browsing";
import {
  forgetMemorySelection,
  type MemoryBatchForgetResult,
} from "@goat2/client-runtime/state/memory";
import * as Option from "effect/Option";
import { useContext, useState } from "react";
import { Menu } from "../../components/ui/Menu";
import { Pressable, View } from "react-native";
import { AppText } from "../../components/ui/AppText";
import { presentMemoryItem } from "@goat2/client-runtime/memory-presentation";
import { useThreadShells } from "../../state/entities";
import { memoryEnvironment as memory } from "../../state/memory";
import { useAtomCommand } from "../../state/use-atom-command";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";
import { Action, Copy, MemoryConfirmation, operationId } from "./memoryScreenParts";
import { useMemoryLifetime } from "./MemoryGenerationSettings";

export function MobileMemoryOriginPicker({
  environmentId,
  origin,
  fromLink,
  onChange,
}: {
  environmentId: EnvironmentId;
  origin?: ScopedThreadRef;
  fromLink?: ScopedThreadRef;
  onChange: (origin?: ScopedThreadRef) => void;
}) {
  const gt = useSafeGT();
  const conversations = useThreadShells().filter(
    (thread) => thread.environmentId === environmentId,
  );
  const linked = fromLink && !conversations.some((thread) => thread.id === fromLink.threadId);
  const items = [
    { id: "all", title: gt("Any conversation") },
    ...(linked ? [{ id: fromLink.threadId, title: gt("This conversation") }] : []),
    ...conversations.map((thread) => ({
      id: thread.id,
      title: thread.id === fromLink?.threadId ? gt("This conversation") : thread.title,
    })),
  ];
  const title = items.find((item) => item.id === origin?.threadId)?.title ?? gt("Any conversation");
  return (
    <Menu
      actions={items}
      onPressAction={({ nativeEvent }) => {
        const thread = conversations.find((conversation) => conversation.id === nativeEvent.event);
        onChange(
          thread
            ? { environmentId, threadId: thread.id }
            : fromLink && fromLink.threadId === nativeEvent.event
              ? fromLink
              : undefined,
        );
      }}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={gt("Saved from conversation · {title}", { title })}
      >
        <Copy>{gt("Saved from conversation · {title}", { title })}</Copy>
      </Pressable>
    </Menu>
  );
}

type BatchState = {
  key: string;
  selecting: boolean;
  selected: ReadonlyMap<MemoryId, { forget: MemoryForgetInput; move: MemoryMoveCandidate | null }>;
  confirmation: boolean;
  busy: boolean;
  results: readonly MemoryBatchForgetResult[];
};

const emptyBatch = (key: string): BatchState => ({
  key,
  selecting: false,
  selected: new Map(),
  confirmation: false,
  busy: false,
  results: [],
});

export function useMobileMemoryBatch(
  environmentId: EnvironmentId,
  enabled: boolean,
  canMove: boolean,
  memorySpaceId: MemorySpaceId,
  filterKey: string,
  refresh: () => void,
  items: readonly MemoryItem[],
  readItems: () => readonly MemoryItem[],
) {
  const gt = useSafeGT();
  const permitted = useAtomValue(memory.forget.permissionAtom(environmentId));
  const allowed = enabled && permitted;
  const live = useMemoryLifetime(environmentId);
  const forget = useAtomCommand(memory.forget, { reportFailure: false });
  const key = `${filterKey}:${allowed}`;
  const [previous, set] = useState(() => emptyBatch(key));
  const state = previous.key === key ? previous : emptyBatch(key);
  if (previous.key !== key) set(state);
  const patch = (update: Partial<BatchState>) =>
    set((current) => (current.key === key ? { ...current, ...update } : current));
  function toggle(memoryId: MemoryId, item?: MemoryItem) {
    const selected = new Map(state.selected);
    if (!selected.delete(memoryId)) {
      if (!item || selected.size >= MEMORY_FORGET_SELECTION_LIMIT) return;
      const request = memoryForgetRequest(item, operationId());
      if (!request) return;
      selected.set(memoryId, { forget: request, move: memoryMoveCandidate(item) });
    }
    patch({ selected });
  }
  async function submit() {
    if (!allowed || !state.confirmation || state.busy) return;
    patch({ confirmation: false, busy: true });
    const results = await forgetMemorySelection(
      [...state.selected.values()].map((item) => item.forget),
      (input) => forget({ environmentId, input }),
    );
    if (!live()) return;
    patch({
      busy: false,
      results,
      selected: new Map(
        results
          .filter((result) => result.status === "Failed")
          .flatMap(({ request }) => {
            const item = state.selected.get(request.memoryId);
            return item ? [[request.memoryId, item] as const] : [];
          }),
      ),
    });
    refresh();
  }
  const moves = [...state.selected.values()].flatMap(({ move }) => (move ? [move] : []));
  const admitted = new Set(
    moves
      .filter((candidate) => memoryMoveCandidateCurrent(candidate, items))
      .map(({ memoryId }) => memoryId),
  );
  const selecting = allowed && state.selecting;
  function selectionRow(memoryId: MemoryId, item?: MemoryItem) {
    const checked = state.selected.has(memoryId);
    const hidden = memoryHiddenSelectionLabel(memoryId);
    if (
      !checked &&
      (!item ||
        item.status === "forgotten" ||
        item.localAvailability.reasons.includes("forget_pending"))
    )
      return <Copy>{hidden}</Copy>;
    const preview = memorySelectionPreview(item);
    return (
      <SettingsSwitchRow
        key={memoryId}
        label={
          preview === undefined ? hidden : gt("Select memory {id}", { id: memoryId.slice(-8) })
        }
        {...(preview === undefined ? {} : { subtitle: preview })}
        disabled={state.busy}
        value={checked}
        onValueChange={() => toggle(memoryId, item)}
      />
    );
  }
  const missing = selecting
    ? [...state.selected.keys()].filter((id) => !items.some((item) => item.memoryId === id))
    : [];
  return {
    selecting,
    row: (item: MemoryItem) => selectionRow(item.memoryId, item),
    hiddenRows: missing.map((id) => selectionRow(id)),
    controls: !allowed ? null : (
      <>
        <Action
          label={state.selecting ? gt("Done selecting") : gt("Select memories")}
          disabled={state.busy}
          onPress={() => (state.selecting ? set(emptyBatch(key)) : patch({ selecting: true }))}
        />
        {state.selecting && canMove ? (
          <MobileMemoryMoveControl
            environmentId={environmentId}
            memorySpaceId={memorySpaceId}
            candidates={moves}
            admitted={admitted}
            isCurrent={(candidate) => memoryMoveCandidateCurrent(candidate, readItems())}
            onMoved={(allMoved) => {
              if (allMoved) set(emptyBatch(key));
              refresh();
            }}
          />
        ) : null}
        {state.selecting ? (
          <Action
            label={gt("Forget {count}", { count: state.selected.size })}
            tone="danger"
            disabled={!state.selected.size || state.busy}
            onPress={() => patch({ confirmation: true })}
          />
        ) : null}
        {state.results.length ? (
          <SettingsSection title={gt("Forget results")}>
            {state.results.map(({ request, status, reason }) => (
              <Copy key={request.memoryId}>
                {gt("Memory {id} · {status}", { id: request.memoryId.slice(-8), status })}
                {reason ? ` · ${reason}` : ""}
              </Copy>
            ))}
          </SettingsSection>
        ) : null}
        {state.confirmation ? (
          <MemoryConfirmation
            title={gt("Forget {count} memories?", { count: state.selected.size })}
            message={gt(
              "Forgotten memories will also be removed from other devices when they sync.",
            )}
            label={gt("Confirm forget")}
            onConfirm={() => void submit()}
            onClose={() => patch({ confirmation: false })}
          />
        ) : null}
      </>
    ),
  };
}

export function MobileMemorySuggestions({
  environmentId,
  memorySpaceId,
  onSaved,
}: {
  environmentId: EnvironmentId;
  memorySpaceId: MemorySpaceId;
  onSaved: () => void;
}) {
  const gt = useSafeGT();
  const registry = useContext(RegistryContext);
  const atom = memory.suggestions({ environmentId, input: { memorySpaceId } });
  const list = useAtomValue(atom);
  const allowed = useAtomValue(memory.acceptSuggestion.permissionAtom(environmentId));
  const canDismiss = useAtomValue(memory.dismissSuggestion.permissionAtom(environmentId));
  const accept = useAtomCommand(memory.acceptSuggestion, { reportFailure: false });
  const dismiss = useAtomCommand(memory.dismissSuggestion, { reportFailure: false });
  const live = useMemoryLifetime(environmentId);
  const [busy, setBusy] = useState<MemoryId | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const suggestions = list._tag === "Success" ? Option.getOrNull(list.value) : null;
  async function act(suggestionId: MemoryId, action: "accept" | "dismiss") {
    if (busy) return;
    setBusy(suggestionId);
    setNotice(null);
    const target = { environmentId, input: { memorySpaceId, suggestionId } };
    if (action === "accept") {
      const result = await accept(target);
      if (!live()) return;
      if (result._tag !== "Success") setNotice(gt("Could not accept this suggestion."));
      else if (result.value.status === "refused")
        setNotice(result.value.reason.replaceAll("_", " "));
      else {
        if (result.value.status === "accepted") setNotice(gt("Memory saved"));
        onSaved();
      }
    } else {
      const result = await dismiss(target);
      if (!live()) return;
      if (result._tag !== "Success") setNotice(gt("Could not dismiss this suggestion."));
    }
    setBusy(null);
    registry.refresh(atom);
  }
  return (
    <SettingsSection title={gt("Suggestions")}>
      {notice ? <Copy>{notice}</Copy> : null}
      {list._tag === "Failure" ? <Copy>{gt("Could not load suggestions")}</Copy> : null}
      {!suggestions?.length ? (
        <>
          {suggestions ? <Copy>{gt("No pending suggestions")}</Copy> : null}
          <Action label={gt("Show suggestions")} onPress={() => registry.refresh(atom)} />
        </>
      ) : null}
      {suggestions?.map((suggestion) => (
        <View key={suggestion.suggestionId}>
          <Copy>{suggestion.text}</Copy>
          <Copy>
            {suggestion.state === "accepting"
              ? gt("Waiting for the memory hub")
              : suggestion.reason.replaceAll("_", " ")}
          </Copy>
          <Action
            label={gt("Accept")}
            disabled={!allowed || busy !== null || suggestion.state === "accepting"}
            onPress={() => void act(suggestion.suggestionId, "accept")}
          />
          <Action
            label={gt("Dismiss")}
            disabled={!canDismiss || busy !== null || suggestion.state === "accepting"}
            onPress={() => void act(suggestion.suggestionId, "dismiss")}
          />
        </View>
      ))}
    </SettingsSection>
  );
}

export function MemoryProvenanceBadge({ item }: { item: MemoryItem }) {
  const text = presentMemoryItem(item).provenanceLabel;
  return text ? (
    <AppText className="self-start rounded-md border border-border px-2 py-1 text-xs text-foreground-muted">
      {text}
    </AppText>
  ) : null;
}
