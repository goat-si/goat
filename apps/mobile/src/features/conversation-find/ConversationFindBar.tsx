import { useEffect, useEffectEvent, useMemo, useRef, useState } from "react";
import { Pressable, Text, TextInput, View, type TextInputInstance } from "react-native";

import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import { useHardwareBack } from "../../lib/backHandler";
import {
  findConversationMatches,
  findExcerpt,
  stepFindIndex,
  type FindEntry,
  type FindMatch,
} from "./conversationFindMatches";
import {
  closeConversationFind,
  setConversationFindQuery,
  useConversationFindOpenId,
  useConversationFindQuery,
  useConversationFindStart,
} from "./conversationFindStore";

/** Matching waits for a pause in typing, so a keystroke costs one bar render and no scan. */
export const FIND_SETTLE_MS = 120;

/** The query after a pause in typing (kept here: the app's query module pulls the whole data layer in). */
function useSettledQuery(query: string): string {
  const [settled, setSettled] = useState(query);
  // oxlint-disable-next-line goat/react-effect-budget -- debounces the typed query before scanning the conversation
  useEffect(() => {
    if (query === settled) return;
    const timer = setTimeout(() => setSettled(query), FIND_SETTLE_MS);
    return () => clearTimeout(timer);
  }, [query, settled]);
  return settled;
}

/** Older history the conversation has not loaded: find covers loaded messages and says so. */
export interface ConversationFindOlder {
  readonly hasMore: boolean;
  readonly loading: boolean;
  readonly onLoad: () => void;
}

function BarButton(props: {
  readonly icon: AppSymbolName;
  readonly label: string;
  readonly disabled?: boolean;
  readonly onPress: () => void;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={props.label}
      accessibilityState={{ disabled: props.disabled === true }}
      disabled={props.disabled}
      onPress={props.onPress}
      hitSlop={4}
      className="min-h-[44px] min-w-[40px] android:min-h-[48px] android:min-w-[44px] items-center justify-center rounded-full active:opacity-70 disabled:opacity-40"
    >
      <SymbolView name={props.icon} size={18} tintColorClassName="accent-icon" />
    </Pressable>
  );
}

/**
 * The find bar over a conversation (GOAT 1's ThreadFindBar on the phone): the field, `1/N`,
 * previous / next, Search history and close. It opens on the newest match, nearest where a chat is
 * read, and moves the conversation to each match through `onReveal`; the excerpt shows which
 * words matched when one message holds several.
 */
export function ConversationFindBar(props: {
  readonly findKey: string;
  readonly entries: ReadonlyArray<FindEntry>;
  readonly placeholder: string;
  readonly onReveal: (match: FindMatch) => void;
  readonly older?: ConversationFindOlder | null;
  readonly onSearchHistory?: ((query: string) => void) | null;
}) {
  const gt = useSafeGT();
  const { findKey, entries } = props;
  const query = useConversationFindQuery();
  const openId = useConversationFindOpenId();
  const start = useConversationFindStart();
  const settled = useSettledQuery(query);
  const matches = useMemo(() => findConversationMatches(entries, settled), [entries, settled]);
  const [selected, setSelected] = useState<{
    readonly query: string;
    readonly entryId: string;
    readonly occurrence: number;
  } | null>(null);
  const selectedIndex =
    selected !== null && selected.query === settled
      ? matches.findIndex(
          (match) => match.entryId === selected.entryId && match.occurrence === selected.occurrence,
        )
      : -1;
  // A history hit's message when the bar opened on one, else the newest match.
  const startIndex = start === null ? -1 : matches.findIndex((match) => match.entryId === start);
  const index = selectedIndex >= 0 ? selectedIndex : startIndex >= 0 ? startIndex : matches.length - 1;
  const active = matches[index] ?? null;
  const hasQuery = settled.trim().length > 0;
  const pending = query !== settled;
  const inputRef = useRef<TextInputInstance>(null);

  // Revealed once per settled query that has matches: when typing settles, or when Load older brings the first
  // matches in. New messages arriving later never move the view the reader is on.
  const revealedFor = useRef<string | null>(null);
  const revealSettled = useEffectEvent(() => {
    if (active === null || revealedFor.current === settled) return;
    revealedFor.current = settled;
    // The history hit's own jump moves the conversation (and loads older history for it).
    if (start !== null) return;
    props.onReveal(active);
  });
  const hasMatches = matches.length > 0;
  // oxlint-disable-next-line goat/react-effect-budget -- moves the conversation to the newest match once typing settles or matches first load
  useEffect(() => {
    if (settled.trim().length > 0) revealSettled();
  }, [settled, hasMatches]);
  // oxlint-disable-next-line goat/react-effect-budget -- a second Cmd+F or header tap focuses the open bar again
  useEffect(() => {
    inputRef.current?.focus();
  }, [openId]);
  useHardwareBack(true, () => {
    closeConversationFind(findKey);
    return true;
  });

  const step = (delta: number) => {
    if (matches.length === 0 || pending) return;
    const next = matches[stepFindIndex(index, matches.length, delta)];
    if (!next) return;
    setSelected({ query: settled, entryId: next.entryId, occurrence: next.occurrence });
    props.onReveal(next);
  };
  const partial = props.older?.hasMore === true;
  const counter = !hasQuery ? "" : matches.length === 0 ? "0/0" : `${index + 1}/${matches.length}`;
  const status = !hasQuery || pending || active !== null
    ? null
    : partial
      ? gt("No results in loaded messages")
      : gt("No results");
  const excerpt = active === null || pending ? null : findExcerpt(active);
  const trimmed = query.trim();
  return (
    <View
      testID="conversation-find-bar"
      className="mx-3 mt-2 rounded-2xl border border-border bg-card px-2 py-1"
    >
      <View className="flex-row items-center gap-1">
        <View className="pl-1">
          <SymbolView name="magnifyingglass" size={16} tintColorClassName="accent-icon-muted" />
        </View>
        <TextInput
          ref={inputRef}
          accessibilityLabel={props.placeholder}
          placeholder={props.placeholder}
          placeholderTextColorClassName="accent-placeholder"
          value={query}
          onChangeText={(text) => setConversationFindQuery(findKey, text)}
          autoFocus
          selectTextOnFocus
          autoCorrect={false}
          autoCapitalize="none"
          returnKeyType="search"
          submitBehavior="submit"
          onSubmitEditing={() => step(-1)}
          maxLength={200}
          className="min-h-[40px] flex-1 px-1 text-base text-foreground"
        />
        <Text
          accessibilityLiveRegion="polite"
          accessibilityLabel={
            hasQuery && matches.length > 0
              ? gt("Match {current} of {total}", { current: index + 1, total: matches.length })
              : undefined
          }
          className="min-w-[36px] text-right text-sm tabular-nums text-foreground-muted"
        >
          {counter}
        </Text>
        <BarButton
          icon="chevron.up"
          label={gt("Previous match")}
          disabled={matches.length === 0}
          onPress={() => step(-1)}
        />
        <BarButton
          icon="chevron.down"
          label={gt("Next match")}
          disabled={matches.length === 0}
          onPress={() => step(1)}
        />
        <BarButton icon="xmark" label={gt("Close find")} onPress={() => closeConversationFind(findKey)} />
      </View>
      {hasQuery || props.onSearchHistory ? (
        <View className="min-h-[36px] flex-row items-center gap-2 pb-1 pl-2">
          <View className="flex-1">
            {excerpt !== null ? (
              <Text numberOfLines={1} className="text-sm text-foreground-muted">
                {excerpt.before}
                <Text className="font-semibold text-foreground">{excerpt.match}</Text>
                {excerpt.after}
              </Text>
            ) : status !== null ? (
              <Text numberOfLines={1} className="text-sm text-foreground-muted">
                {status}
              </Text>
            ) : partial ? (
              <Text numberOfLines={1} className="text-sm text-foreground-muted">
                {gt("Searching loaded messages")}
              </Text>
            ) : null}
          </View>
          {partial && props.older ? (
            <Pressable
              accessibilityRole="button"
              disabled={props.older.loading}
              onPress={props.older.onLoad}
              className="min-h-[44px] android:min-h-[48px] justify-center px-1 active:opacity-70 disabled:opacity-40"
            >
              <Text className="text-sm font-semibold text-foreground">
                {props.older.loading ? gt("Loading…") : gt("Load older")}
              </Text>
            </Pressable>
          ) : null}
          {props.onSearchHistory ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Search history")}
              onPress={() => props.onSearchHistory?.(trimmed)}
              className="min-h-[44px] android:min-h-[48px] flex-row items-center gap-1 px-1 active:opacity-70"
            >
              <SymbolView name="clock.arrow.circlepath" size={15} tintColorClassName="accent-icon" />
              <Text className="text-sm font-semibold text-foreground">{gt("Search history")}</Text>
            </Pressable>
          ) : null}
        </View>
      ) : null}
    </View>
  );
}
