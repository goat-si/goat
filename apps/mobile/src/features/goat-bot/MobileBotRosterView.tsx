import { Fragment, useRef, useState, type ReactNode } from "react";
import { SHAPES } from "@goat2/bot-face/shapes";
import type { BotRosterEntry } from "@goat2/client-runtime/goatBot";
import {
  FACE_MOTION_RANK,
  goatBotFaceLabel,
  goatBotFaceSpoken,
  goatBotPreviewText,
  goatBotAccent,
} from "@goat2/client-runtime/goatBot";
import { BotId, type BotProfile, type ChannelTaskId, type EnvironmentId } from "@goat2/contracts";
import {
  Platform,
  Pressable,
  ScrollView,
  View,
  type NativeScrollEvent,
  type NativeSyntheticEvent,
  type ScrollViewInstance,
  type ViewInstance,
} from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { useWorkspaceTabs } from "../workspace/WorkspaceTabsContext";
import { Button } from "../../components/ui/Button";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText } from "../../components/ui/AppText";
import { MOBILE_CHROME_MAX_FONT_SCALE } from "../../lib/typography";
import { GoatBotFaceAvatar } from "./GoatBotFace";
import { hasMobileBotAvatarImage } from "./mobileBotAvatarPath";
import { useMobileGoatBotFace, useMobileGoatBotFaceMotion } from "./useMobileGoatBotFace";
import { useMobileMemberStatus } from "./useMobileMemberStatus";
import { MobileBotRowSignalMarks } from "./MobileBotRowSignalMarks";
import { useMobileBotRowSignals } from "./useMobileBotRowSignals";
import { mobileGoatBotMemberPicture } from "./mobileGoatBotMembers";
import { goatBotPicture } from "./goatBotAvatarPicture";
import { MobileNeedsYouStrip } from "./MobileNeedsYouStrip";
import { useSafeGT } from "../../i18n/safeGT";

/** Servers without member bots keep New bot disabled. */
const ignorePress = () => undefined;
import type { MobileHomeMode } from "./goatBotHomeMode";

export function MobileHomeSegments(props: {
  mode: MobileHomeMode;
  onSelect: (mode: MobileHomeMode) => void;
}) {
  const gt = useSafeGT();
  const { themeAppearance } = useAppearancePreferences();
  const dark = themeAppearance === "dark";
  return (
    <View
      className={
        dark
          ? "mx-4 my-2 flex-row rounded-lg bg-card p-1"
          : "mx-4 my-2 flex-row rounded-lg bg-grouped-card p-1"
      }
    >
      {(
        [
          ["bot", gt("Bots")],
          ["thread", gt("Threads")],
        ] as const
      ).map(([mode, label]) => (
        <Pressable
          key={mode}
          accessibilityRole="button"
          accessibilityState={{ selected: props.mode === mode }}
          onPress={() => props.onSelect(mode)}
          className={
            mode === props.mode
              ? dark
                ? "min-h-[44px] flex-1 items-center justify-center rounded-md bg-grouped-card px-3 py-2"
                : "min-h-[44px] flex-1 items-center justify-center rounded-md bg-card px-3 py-2"
              : "min-h-[44px] flex-1 items-center justify-center rounded-md px-3 py-2"
          }
        >
          <AppText
            numberOfLines={1}
            maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE}
            className="text-sm font-semibold text-foreground"
          >
            {label}
          </AppText>
        </Pressable>
      ))}
    </View>
  );
}

export function MobileBotRosterView(props: {
  header?: ReactNode;
  bots: ReadonlyArray<BotRosterEntry>;
  selectedKey?: string | null;
  slackEnabled: boolean;
  preview?: string;
  unread?: boolean;
  /** The main bot's computer may no longer be read here (refused or removed): its tile rests. */
  mainUnreadable?: boolean;
  /** The main bot's computer, whose Home may govern its work signals. */
  mainEnvironmentId?: EnvironmentId | null;
  onOpenBot: (bot: BotRosterEntry) => void;
  /** Opens one task in its bot's chat, from an ask in the Needs you strip. */
  onOpenTask?: (bot: BotRosterEntry, taskId: ChannelTaskId) => void;
  /** An ask in the Needs you strip names a bot this list doesn't hold yet. */
  onUnknownBot?: (() => void) | undefined;
  /** The roster is on screen; it stays mounted under other pages on some layouts. */
  visible?: boolean;
  /** A New bot under way: its Creating…, failure or created row, after the members. */
  newBotRow?: ReactNode;
  /** Member bots: shown ones are in `bots`; these two lists carry the reverse states. */
  members?: {
    readonly hidden: ReadonlyArray<BotProfile>;
    readonly deleted: ReadonlyArray<BotProfile>;
    readonly canCreate: boolean;
    /** Why New bot and Restore cannot be used now (the computer is offline); said to the screen reader. */
    readonly unavailable?: string;
    readonly onNewBot: () => void;
    readonly onTemplates?: () => void;
    /** Edit, hide, show, delete or restore; the panel asks what to do. */
    readonly onLongPressBot: (bot: BotRosterEntry) => void;
    /** Where the panel opens a row's actions as a menu around the row (Android), it draws the row. */
    readonly menuRow?: (
      bot: BotRosterEntry,
      row: (onLongPress: () => void) => ReactNode,
    ) => ReactNode;
    /** Whether this person may restore a deleted bot; its row then offers Restore. */
    readonly canRestore: boolean;
    readonly onRestoreDeleted: (bot: BotProfile) => void;
  };
}) {
  const gt = useSafeGT();
  const [hiddenOpen, setHiddenOpen] = useState(false);
  const insets = useSafeAreaInsets();
  // Like the other workspace lists: the last row clears the tab bar; iOS already insets the safe area.
  const bottomClearance =
    Math.max(insets.bottom, useWorkspaceTabs()?.bottomClearance ?? 0) -
    (Platform.OS === "ios" ? insets.bottom : 0);
  const mainFace = useMobileGoatBotFace(
    null,
    props.mainUnreadable ? null : undefined,
    undefined,
    props.mainUnreadable,
  );
  const mainSignals = useMobileBotRowSignals({
    environmentId: props.mainEnvironmentId ?? null,
    botId: BotId.make("main"),
  });
  const mainFaceLabel = goatBotFaceLabel(mainFace.state);
  const mainEntry = props.bots.find((bot) => bot.kind === "main");
  const mainEmoji = goatBotPicture(mainEntry?.profile?.avatar);
  const { scrollRef, rowRef, onScreen, measure, hold, settle, measureUnlessCoasting } =
    useRowOnScreen();
  // An emoji or custom image has no animated eyes, so the main row then never takes the one moving face.
  const mainHasImage = hasMobileBotAvatarImage(mainEntry?.profile?.avatarImageUrl);
  const mainMotion = useMobileGoatBotFaceMotion(
    mainFace.state,
    FACE_MOTION_RANK.list,
    mainFace.since,
    onScreen && !mainHasImage && (mainEmoji === null || Object.hasOwn(SHAPES, mainEmoji)),
  );
  // A row with its long press, through the panel's menu when it draws one.
  const withMenu = (
    bot: BotRosterEntry,
    row: (onLongPress: (() => void) | undefined) => ReactNode,
  ) =>
    props.members?.menuRow
      ? props.members.menuRow(bot, row)
      : row(props.members ? () => props.members?.onLongPressBot(bot) : undefined);
  return (
    <ScrollView
      ref={scrollRef}
      className="flex-1 bg-screen"
      contentInsetAdjustmentBehavior="automatic"
      contentContainerStyle={{ paddingBottom: bottomClearance }}
      onLayout={measure}
      onScrollBeginDrag={hold}
      onMomentumScrollBegin={hold}
      onScrollEndDrag={measureUnlessCoasting}
      onMomentumScrollEnd={settle}
    >
      {props.header}
      <MobileNeedsYouStrip
        bots={props.bots}
        hidden={props.members?.hidden ?? []}
        environmentId={props.mainEnvironmentId ?? null}
        visible={props.visible ?? true}
        onOpenAsk={props.onOpenTask ?? ((bot) => props.onOpenBot(bot))}
        onUnknownBot={props.onUnknownBot}
      />
      {props.bots.map((bot) => {
        const key = bot.kind === "main" ? "main" : `bot:${bot.profile.botId}`;
        const selected = props.selectedKey === key;
        if (bot.kind === "main") {
          // The main bot leads the list as one tile, like a contact the person returns to most.
          // Keyed by its computer too, so a switch closes a menu opened on the other one. Android
          // wraps the tile in its menu, so this view re-measures when the tile moves in the list.
          return (
            <View key={`main:${props.mainEnvironmentId ?? ""}`} onLayout={measure}>
              {withMenu(bot, (longPress) => (
                <Pressable
                  ref={rowRef}
                  onLayout={measure}
                  accessibilityRole="button"
                  onPress={() => props.onOpenBot(bot)}
                  onLongPress={longPress}
                  accessibilityState={{ selected }}
                  accessibilityLabel={[
                    mainFaceLabel,
                    bot.profile?.name ?? "GOAT Bot",
                    props.unread ? gt("unread") : null,
                    ...(mainSignals?.spoken ?? []),
                    props.preview || null,
                  ]
                    .filter((part) => part !== null)
                    .join(", ")}
                  className={
                    selected
                      ? "mx-4 my-2 items-center gap-2 rounded-2xl bg-thread-selected px-4 py-4"
                      : "mx-4 my-2 items-center gap-2 rounded-2xl px-4 py-4"
                  }
                >
                  <GoatBotFaceAvatar
                    state={mainFace.state}
                    size={88}
                    motion={mainMotion}
                    emoji={mainEmoji}
                    avatarImageUrl={bot.profile?.avatarImageUrl}
                    avatarEnvironmentId={props.mainEnvironmentId ?? null}
                    imageCrop={bot.profile?.avatarCrop}
                    accent={bot.profile?.color ? goatBotAccent({ role: "member", color: bot.profile.color }) : undefined}
                    surface={selected ? "selected" : "screen"}
                  />
                  <View className="max-w-full flex-row items-center gap-2">
                    <AppText
                      numberOfLines={1}
                      className="shrink text-base font-semibold text-foreground"
                    >
                      {bot.profile?.name ?? "GOAT Bot"}
                    </AppText>
                    <MobileBotRowSignalMarks signals={mainSignals} />
                  </View>
                  {props.preview ? (
                    <View className="max-w-full flex-row items-center gap-1">
                      {props.unread ? (
                        <View
                          accessibilityElementsHidden
                          className="h-2 w-2 rounded-full bg-adaptive-blue-500-400"
                        />
                      ) : null}
                      <AppText numberOfLines={1} className="shrink text-sm text-foreground-muted">
                        {props.preview}
                      </AppText>
                    </View>
                  ) : null}
                  {props.slackEnabled ? (
                    <AppText className="text-xs text-foreground-muted">{gt("Also in Slack")}</AppText>
                  ) : null}
                </Pressable>
              ))}
            </View>
          );
        }
        return (
          <Fragment key={`${bot.profile.environmentId}:${key}`}>
            {withMenu(bot, (longPress) => (
              <MemberRow
                bot={bot.profile}
                selected={selected}
                onPress={() => props.onOpenBot(bot)}
                onLongPress={longPress}
              />
            ))}
          </Fragment>
        );
      })}
      {props.newBotRow}
      {props.members && props.members.hidden.length > 0 ? (
        <View>
          <Pressable
            accessibilityRole="button"
            accessibilityState={{ expanded: hiddenOpen }}
            onPress={() => setHiddenOpen((open) => !open)}
            className="min-h-[44px] justify-center px-4 py-3"
          >
            <AppText className="text-foreground-muted">
              {gt("Hidden bots ({count})", { count: props.members.hidden.length })}
            </AppText>
          </Pressable>
          {hiddenOpen
            ? props.members.hidden.map((profile) => (
                <Fragment key={`${profile.environmentId}:${profile.botId}`}>
                  {withMenu({ kind: "member", profile }, (longPress) => (
                    <MemberRow
                      bot={profile}
                      hidden
                      onPress={() => props.onOpenBot({ kind: "member", profile })}
                      onLongPress={longPress}
                    />
                  ))}
                </Fragment>
              ))
            : null}
        </View>
      ) : null}
      {props.members && props.members.deleted.length > 0 ? (
        <View>
          <AppText accessibilityRole="header" className="px-4 pt-3 text-foreground-muted">
            {gt("Deleted bots")}
          </AppText>
          {props.members.canRestore && props.members.unavailable !== undefined ? (
            <AppText
              accessibilityElementsHidden
              importantForAccessibility="no-hide-descendants"
              className="px-4 text-sm text-foreground-muted"
            >
              {gt("Restore: {reason}", {
                reason: props.members.unavailable.replace(/^Unavailable/, "unavailable"),
              })}
            </AppText>
          ) : null}
          {props.members.deleted.map((profile) => (
            <View key={profile.botId} className="flex-row items-center pr-4">
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("{name}, deleted", { name: profile.name })}
                accessibilityHint={gt("Opens its archived conversation")}
                {...(props.members?.canRestore && props.members.unavailable === undefined
                  ? { onLongPress: () => props.members?.onRestoreDeleted(profile) }
                  : {})}
                onPress={() => props.onOpenBot({ kind: "member", profile })}
                className="min-h-[44px] flex-1 flex-row items-center justify-between px-4 py-3"
              >
                <AppText className="text-foreground-muted">{profile.name}</AppText>
                <AppText className="text-foreground-muted">{gt("Deleted")}</AppText>
              </Pressable>
              {props.members?.canRestore ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel={gt("Restore {name}", { name: profile.name })}
                  disabled={props.members.unavailable !== undefined}
                  accessibilityState={{ disabled: props.members.unavailable !== undefined }}
                  {...(props.members.unavailable === undefined
                    ? {}
                    : { accessibilityHint: props.members.unavailable })}
                  onPress={() => props.members?.onRestoreDeleted(profile)}
                  className="min-h-[44px] min-w-[44px] items-center justify-center px-3"
                >
                  <AppText
                    maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE}
                    className={
                      props.members.unavailable === undefined
                        ? "font-goat-medium text-primary-text"
                        : "font-goat-medium text-foreground-muted"
                    }
                  >
                    {gt("Restore")}
                  </AppText>
                </Pressable>
              ) : null}
            </View>
          ))}
        </View>
      ) : null}
      <View className="px-4 py-3">
        {props.members ? (
          <>
            <Button
              label={gt("New bot")}
              icon="plus"
              disabled={!props.members.canCreate}
              fullWidth
              {...(props.members.unavailable === undefined
                ? {}
                : { accessibilityHint: props.members.unavailable })}
              onPress={props.members.onNewBot}
            />
            {props.members.onTemplates && (
              <Button
                label={gt("From a template")}
                fullWidth
                disabled={!props.members.canCreate}
                onPress={props.members.onTemplates}
              />
            )}
            {props.members.unavailable === undefined ? null : (
              // The hint says it to a screen reader; this says it on screen.
              <AppText
                accessibilityElementsHidden
                importantForAccessibility="no-hide-descendants"
                className="pt-2 text-center text-sm text-foreground-muted"
              >
                {props.members.unavailable}
              </AppText>
            )}
          </>
        ) : (
          <Button
            label={gt("New bot · Unavailable")}
            icon="plus"
            disabled
            fullWidth
            accessibilityHint={gt("Update this computer to create more bots.")}
            onPress={ignorePress}
          />
        )}
      </View>
    </ScrollView>
  );
}

/**
 * A member's row: its face (still, since only the main row and headers move), its name with what
 * waits on the person, and the newest message as one line, or its purpose before it has talked.
 * The spoken label carries the same state, since the button hides its children from VoiceOver.
 */
function MemberRow(props: {
  readonly bot: BotProfile;
  readonly selected?: boolean;
  readonly hidden?: boolean;
  readonly onPress: () => void;
  readonly onLongPress: (() => void) | undefined;
}) {
  const gt = useSafeGT();
  const { bot } = props;
  const member = useMobileMemberStatus(bot);
  const { waitingState, latest, unread, status } = member;
  const signals = useMobileBotRowSignals({
    environmentId: bot.environmentId,
    botId: bot.botId,
    waiting: waitingState,
  });
  // Where Home governs, a count that could not be read is marked unavailable, not shown stale.
  const stale = signals !== null && waitingState === "unavailable";
  const waitingCount = stale ? 0 : member.waitingCount;
  const face = useMobileGoatBotFace(
    null,
    // A member this phone may no longer read rests: its retained conversation says nothing.
    member.unreadable ? null : { environmentId: bot.environmentId, threadId: bot.sessionThreadId },
    // A status whose refresh failed is not read for the face either; it keeps the face it had.
    { status: stale ? null : status },
    member.unreadable,
  );
  const latestText = latest === undefined ? "" : goatBotPreviewText(latest.text);
  const line =
    latestText !== ""
      ? latest?.author === "person"
        ? gt("You: {text}", { text: latestText })
        : latestText
      : bot.purpose.trim();
  // The state comes first and says waiting once, with its count; the badge stays silent.
  const label = [
    goatBotFaceSpoken(face.state, waitingCount),
    bot.name,
    props.hidden ? gt("hidden") : null,
    unread ? gt("unread") : null,
    ...(signals?.spoken ?? []),
    line || null,
  ]
    .filter((part) => part !== null)
    .join(", ");
  return (
    <Pressable
      accessibilityRole="button"
      onPress={props.onPress}
      onLongPress={props.onLongPress}
      accessibilityState={{ selected: props.selected === true }}
      accessibilityLabel={label}
      className={
        props.selected
          ? "min-h-[44px] flex-row items-center gap-3 bg-thread-selected px-4 py-3"
          : "min-h-[44px] flex-row items-center gap-3 px-4 py-3"
      }
    >
      <GoatBotFaceAvatar
        state={face.state}
        size={40}
        motion={null}
        emoji={bot.avatar ?? mobileGoatBotMemberPicture(bot)}
        avatarImageUrl={bot.avatarImageUrl}
        avatarEnvironmentId={bot.environmentId}
        imageCrop={bot.avatarCrop}
        accent={goatBotAccent(bot)}
        surface={props.selected === true ? "selected" : "screen"}
      />
      <View className="min-w-0 flex-1 gap-0.5">
        <View className="min-w-0 flex-row items-center gap-2">
          <AppText numberOfLines={1} className="shrink font-semibold text-foreground">
            {bot.name}
          </AppText>
          <MobileBotRowSignalMarks signals={signals} />
          {waitingCount > 0 ? (
            // The bubble sets waiting apart from the unread pill by shape; on a selected light row
            // the warning colour falls under 4.5:1, so a selected row's mark takes its text colour.
            <View
              accessibilityElementsHidden
              importantForAccessibility="no-hide-descendants"
              className="flex-row items-center gap-0.5"
            >
              <SymbolView
                name="questionmark.bubble"
                size={13}
                tintColorClassName={
                  props.selected === true
                    ? "accent-thread-selected-foreground"
                    : "accent-warning-foreground"
                }
              />
              <AppText
                maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE}
                className={
                  props.selected === true
                    ? "text-xs font-semibold text-thread-selected-foreground"
                    : "text-xs font-semibold text-warning-foreground"
                }
              >
                {waitingCount}
              </AppText>
            </View>
          ) : null}
        </View>
        {line ? (
          <View className="min-w-0 flex-row items-center gap-1">
            {unread ? (
              <View
                accessibilityElementsHidden
                className="h-2 w-2 rounded-full bg-adaptive-blue-500-400"
              />
            ) : null}
            <AppText numberOfLines={1} className="shrink text-sm text-foreground-muted">
              {line}
            </AppText>
          </View>
        ) : null}
      </View>
    </Pressable>
  );
}

/**
 * Whether the main row is inside the roster's visible area, measured in window coordinates. False
 * until measured and from a scroll's start to its end; a generation drops any measurement that
 * lands after a scroll began, the layout changed or the roster unmounted.
 */
function useRowOnScreen() {
  const scrollNode = useRef<ScrollViewInstance | null>(null);
  const rowRef = useRef<ViewInstance>(null);
  const generation = useRef(0);
  const scrolling = useRef(false);
  const [onScreen, setOnScreen] = useState(false);
  const scrollRef = (node: ScrollViewInstance | null) => {
    scrollNode.current = node;
    return () => {
      scrollNode.current = null;
      generation.current += 1;
    };
  };
  const measure = () => {
    generation.current += 1;
    const pass = generation.current;
    const scroll = scrollNode.current;
    const row = rowRef.current;
    if (scrolling.current || scroll === null || row === null) return;
    scroll.measureInWindow((_scrollX, scrollTop, _scrollWidth, scrollHeight) => {
      row.measureInWindow((_rowX, rowTop, _rowWidth, rowHeight) => {
        if (pass !== generation.current || scrolling.current) return;
        setOnScreen(
          rowHeight > 0 &&
            scrollHeight > 0 &&
            rowTop + rowHeight > scrollTop &&
            rowTop < scrollTop + scrollHeight,
        );
      });
    });
  };
  const hold = () => {
    scrolling.current = true;
    generation.current += 1;
    setOnScreen(false);
  };
  const settle = () => {
    scrolling.current = false;
    measure();
  };
  // A drag released with speed coasts on; its momentum end measures instead.
  const measureUnlessCoasting = (event: NativeSyntheticEvent<NativeScrollEvent>) => {
    const velocity = event.nativeEvent.velocity;
    if (velocity === undefined || (Math.abs(velocity.x) < 0.05 && Math.abs(velocity.y) < 0.05)) {
      settle();
    }
  };
  return { scrollRef, rowRef, onScreen, measure, hold, settle, measureUnlessCoasting };
}
