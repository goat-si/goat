import {
  GOAT2_HISTORY_SEARCH_METHOD,
  type Goat2HistoryHit,
  type Goat2HistoryScope,
} from "@goat2/client/history-search";
import type { Goat2HistorySearchClient } from "../../connection/goat2RuntimeBridge";
import { LegendList } from "@legendapp/list/react-native";
import * as Effect from "effect/Effect";
import { memo, useEffect, useRef, useState } from "react";
import { Pressable, Text, TextInput, View } from "react-native";
import { AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";

import { SymbolView } from "../../components/ui/AppSymbol";
import { Chip } from "../../components/ui/Chip";
import { useSafeGT } from "../../i18n/safeGT";

/** Wait after a keystroke before asking the host, as the web dialog does. */
export const HISTORY_SEARCH_DEBOUNCE_MS = 160;
const SCOPES: ReadonlyArray<Goat2HistoryScope> = ["thread", "subtree", "all"];
// Title, author line and a three-line snippet with the row's vertical padding.
const ESTIMATED_HIT_HEIGHT = 76;

interface Outcome {
  readonly status: "idle" | "searching" | "done" | "failed";
  readonly hits: ReadonlyArray<Goat2HistoryHit>;
  readonly localOnly: boolean;
}
const IDLE: Outcome = { status: "idle", hits: [], localOnly: false };

const when = (at: string | null) => {
  if (at === null) return null;
  const time = Date.parse(at);
  return Number.isNaN(time) ? null : new Date(time).toLocaleString();
};

const HistoryHitRow = memo(function HistoryHitRow(props: {
  readonly hit: Goat2HistoryHit;
  readonly showTitle: boolean;
  readonly onOpenHit: (hit: Goat2HistoryHit) => void;
}) {
  const gt = useSafeGT();
  const { hit, onOpenHit } = props;
  const at = when(hit.messageCreatedAt);
  const who = hit.source === "user" ? gt("You") : hit.source === "assistant" ? gt("Assistant") : gt("Title");
  return (
    <Pressable
      accessibilityRole="button"
      onPress={() => onOpenHit(hit)}
      className="min-h-[44px] gap-0.5 border-b border-border-subtle py-2 active:opacity-70"
    >
      {props.showTitle ? (
        <Text numberOfLines={1} className="text-sm font-semibold text-foreground">
          {hit.hostName ? `${hit.title} · ${hit.hostName}` : hit.title}
        </Text>
      ) : null}
      <Text numberOfLines={1} className="text-xs text-foreground-muted">
        {at === null ? who : `${who} · ${at}`}
      </Text>
      <Text numberOfLines={3} className="text-sm text-foreground">
        {hit.snippet}
      </Text>
    </Pressable>
  );
});

/**
 * W4-1 history search on the phone, opened from the find bar with its words: exact words in past messages of
 * This thread (a bot's chat), its subtree (subagents, launched threads, forks) or everywhere. The web's dialog
 * (HistorySearchDialog.tsx) opens from the find bar without a project, so it offers these three tabs too.
 */
export function HistorySearchSheet(props: {
  readonly client: Goat2HistorySearchClient;
  /** The phone's id of the conversation's thread. */
  readonly threadId: string;
  readonly thisLabel: string;
  readonly initialQuery: string;
  readonly onClose: () => void;
  readonly onOpenHit: (hit: Goat2HistoryHit, query: string) => void;
}) {
  const gt = useSafeGT();
  const [scope, setScope] = useState<Goat2HistoryScope>("thread");
  const [query, setQuery] = useState(props.initialQuery);
  const [outcome, setOutcome] = useState<Outcome>(IDLE);
  const sequence = useRef(0);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  function search(nextQuery: string, nextScope: Goat2HistoryScope) {
    if (timer.current !== null) clearTimeout(timer.current);
    const id = ++sequence.current;
    if (Array.from(nextQuery.trim()).length < 2) {
      setOutcome(IDLE);
      return;
    }
    setOutcome((previous) => ({ ...previous, status: "searching" }));
    timer.current = setTimeout(() => {
      const input = { query: nextQuery, scope: nextScope, threadId: props.threadId };
      void Effect.runPromise(props.client[GOAT2_HISTORY_SEARCH_METHOD](input)).then(
        (result) => {
          if (id === sequence.current) {
            setOutcome({ status: "done", hits: result.hits, localOnly: result.localOnly });
          }
        },
        () => {
          if (id === sequence.current) setOutcome({ status: "failed", hits: [], localOnly: false });
        },
      );
    }, HISTORY_SEARCH_DEBOUNCE_MS);
  }

  // oxlint-disable-next-line goat/react-effect-budget -- runs the find bar's words once as the sheet opens, and drops a pending search when it closes
  useEffect(() => {
    if (props.initialQuery) search(props.initialQuery, scope);
    return () => {
      sequence.current += 1;
      if (timer.current !== null) clearTimeout(timer.current);
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- only the opening query; typing and tabs search from their handlers
  }, []);

  const scopeLabel = (value: Goat2HistoryScope) =>
    value === "thread" ? props.thisLabel : value === "subtree" ? gt("Subtree") : gt("All chats");
  const trimmed = query.trim();
  const openHit = (hit: Goat2HistoryHit) => props.onOpenHit(hit, trimmed);
  // This thread's hits all belong to it, so only the other tabs name each hit's thread.
  const showTitle = scope !== "thread";
  // Recycled containers re-render a row only when its data or extraData changes.
  const listExtraData = { openHit, showTitle };
  return (
    <AdaptiveSheetContainer kind="document" className="flex-1 bg-sheet" visible animationType="slide" presentationStyle="pageSheet" onRequestClose={props.onClose}>
      <View testID="history-search-sheet" className="flex-1 gap-3 bg-sheet px-4 pt-4">
        <View className="flex-row items-center justify-between">
          <Text accessibilityRole="header" className="text-lg font-semibold text-foreground">
            {gt("Search history")}
          </Text>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Close")}
            onPress={props.onClose}
            className="min-h-[44px] min-w-[44px] android:min-h-[48px] android:min-w-[48px] items-center justify-center rounded-full active:opacity-70"
          >
            <SymbolView name="xmark" size={18} tintColorClassName="accent-icon" />
          </Pressable>
        </View>
        <TextInput
          accessibilityLabel={gt("Search past messages")}
          placeholder={gt("Search past messages")}
          placeholderTextColorClassName="accent-placeholder"
          value={query}
          onChangeText={(text) => {
            setQuery(text);
            search(text, scope);
          }}
          autoFocus={props.initialQuery.length === 0}
          autoCorrect={false}
          autoCapitalize="none"
          returnKeyType="search"
          maxLength={200}
          className="min-h-[44px] rounded-lg border border-border-subtle px-3 py-2 text-base text-foreground"
        />
        <View accessibilityRole="tablist" className="flex-row gap-2">
          {SCOPES.map((value) => (
            <Chip
              key={value}
              label={scopeLabel(value)}
              selected={scope === value}
              onPress={() => {
                setScope(value);
                search(query, value);
              }}
            />
          ))}
        </View>
        {outcome.localOnly && outcome.status === "done" ? (
          <Text className="text-sm text-foreground-muted">{gt("Searched this computer only.")}</Text>
        ) : null}
        {outcome.status === "searching" ? (
          <Text className="text-sm text-foreground-muted">{gt("Searching…")}</Text>
        ) : outcome.status === "failed" ? (
          <Pressable
            accessibilityRole="button"
            onPress={() => search(query, scope)}
            className="min-h-[44px] justify-center"
          >
            <Text className="text-sm text-foreground-muted">{gt("Couldn't search history. Try again")}</Text>
          </Pressable>
        ) : outcome.status === "done" && outcome.hits.length === 0 ? (
          <Text className="text-sm text-foreground-muted">{gt("No results")}</Text>
        ) : null}
        <LegendList
          className="flex-1"
          data={outcome.hits}
          extraData={listExtraData}
          keyExtractor={(hit, index) => `${hit.threadId}:${hit.messageId ?? "title"}:${index}`}
          keyboardShouldPersistTaps="handled"
          recycleItems
          estimatedItemSize={ESTIMATED_HIT_HEIGHT}
          renderItem={({ item }) => (
            <HistoryHitRow hit={item} showTitle={showTitle} onOpenHit={openHit} />
          )}
        />
      </View>
    </AdaptiveSheetContainer>
  );
}
