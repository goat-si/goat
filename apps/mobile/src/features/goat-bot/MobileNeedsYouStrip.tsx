import type { BotRosterEntry } from "@goat2/client-runtime/goatBot";
import {
  type BotProfile,
  type ChannelOpenAsk,
  type ChannelTaskId,
  type EnvironmentId,
  MAIN_BOT_ID,
} from "@goat2/contracts";
import { useEffect, useRef, useState } from "react";
import { Pressable, View } from "react-native";
import { AppText } from "../../components/ui/AppText";
import { MOBILE_CHROME_MAX_FONT_SCALE } from "../../lib/typography";

import { useSafeGT } from "../../i18n/safeGT";
import { SymbolView } from "../../components/ui/AppSymbol";
import { goatBotTime } from "./GoatBotMessageParts";
import { useMobileOpenAsks } from "./useMobileOpenAsks";

/**
 * Above the bot list: how much waits on the person across every bot, and the newest ask with its
 * bot and time, in one line. It opens in place to the asks, newest first; an ask opens its task in
 * its bot's chat. A failed or partial read says so rather than looking like nothing waits.
 */
export function MobileNeedsYouStrip(props: {
  /** The shown bots; hidden members still have asks, and open from here too. */
  readonly bots: ReadonlyArray<BotRosterEntry>;
  readonly hidden: ReadonlyArray<BotProfile>;
  /** The computer the roster lists bots from; the asks are read from the same one. */
  readonly environmentId: EnvironmentId | null;
  /** The roster is on screen; coming back into view reads the asks again. */
  readonly visible: boolean;
  readonly onOpenAsk: (bot: BotRosterEntry, taskId: ChannelTaskId) => void;
  /**
   * An ask names a bot the profiles don't hold yet, such as one made on another device: read the
   * bot list again. Called once per set of unknown bots each time the roster is in view; left out
   * while the list is still loading.
   */
  readonly onUnknownBot?: (() => void) | undefined;
}) {
  const gt = useSafeGT();
  const open = useMobileOpenAsks(props.environmentId, props.visible);
  const [expanded, setExpanded] = useState(false);
  const members = [
    ...props.bots.flatMap((entry) => (entry.kind === "member" ? [entry.profile] : [])),
    ...props.hidden,
  ];
  const known = new Set(members.map((member) => member.botId));
  const unknown =
    open.state === "ready"
      ? [
          ...new Set(
            open.asks
              .map((ask) => ask.botId)
              .filter((botId) => botId !== MAIN_BOT_ID && !known.has(botId)),
          ),
        ]
          .sort()
          .join(" ")
      : "";
  const askedFor = useRef<string | null>(null);
  const onUnknownBot = props.onUnknownBot;
  // oxlint-disable-next-line goat/react-effect-budget -- The bot list is server data; read it again when an ask names a bot it lacks.
  useEffect(() => {
    if (!props.visible) {
      askedFor.current = null;
      return;
    }
    if (unknown === "" || onUnknownBot === undefined || askedFor.current === unknown) return;
    askedFor.current = unknown;
    onUnknownBot();
  }, [props.visible, unknown, onUnknownBot]);
  if (open.state === "failed") {
    return (
      <View className="mx-4 my-2 rounded-2xl bg-goat-bot-message">
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Couldn't check what waits for you. Try again")}
          onPress={open.retry}
          className="min-h-[44px] justify-center px-4 py-2"
        >
          <AppText className="text-foreground-muted">
            {gt("Couldn't check what waits for you.")}{" "}
            <AppText className="text-foreground">{gt("Try again")}</AppText>
          </AppText>
        </Pressable>
      </View>
    );
  }
  if (open.state === "cached") {
    if (open.total === 0 && !open.truncated) return null;
    return (
      <View className="mx-4 my-2 rounded-2xl bg-goat-bot-message px-4 py-3">
        <AppText className="font-semibold text-foreground">
          {gt("Needs you · {count}", { count: String(open.total) + (open.truncated ? "+" : "") })}
        </AppText>
        <AppText className="text-xs text-foreground-muted">
          {gt("As of {time}", { time: new Date(open.readAt).toLocaleString() })}
        </AppText>
      </View>
    );
  }
  if (open.state === "unavailable") {
    return (
      <View className="mx-4 my-2 rounded-2xl bg-goat-bot-message">
        <AppText className="min-h-[44px] px-4 py-3 text-foreground-muted">
          {gt("Needs you · unavailable while {computer} is offline", { computer: open.computer })}
        </AppText>
      </View>
    );
  }
  if (open.state !== "ready" || (open.total === 0 && !open.truncated)) return null;
  const main = props.bots.find((entry) => entry.kind === "main") ?? null;
  // Each ask names its bot; one not among the profiles yet has no destination until they load.
  const botOf = (ask: ChannelOpenAsk): { entry: BotRosterEntry | null; name: string } => {
    if (ask.botId === MAIN_BOT_ID) return { entry: main, name: main?.profile?.name ?? "GOAT Bot" };
    const profile = members.find((member) => member.botId === ask.botId);
    return profile === undefined
      ? { entry: null, name: gt("A bot") }
      : { entry: { kind: "member", profile }, name: profile.name };
  };
  const count = `${open.total}${open.truncated ? "+" : ""}`;
  const title = open.total > 0 ? gt("Needs you · {count}", { count }) : gt("Needs you");
  const stale =
    open.staleRetry === null ? null : (
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={gt("Couldn't refresh, this may be out of date. Try again")}
        onPress={open.staleRetry}
        className="min-h-[44px] justify-center border-t border-border px-4 py-2"
      >
        <AppText className="text-xs text-foreground-muted">
          {gt("Couldn't refresh, this may be out of date.")}{" "}
          <AppText className="text-foreground">{gt("Try again")}</AppText>
        </AppText>
      </Pressable>
    );
  const newest = open.asks[0];
  if (newest === undefined) {
    // The server stopped before it read all the waiting work, and found none in what it read.
    return (
      <View className="mx-4 my-2 overflow-hidden rounded-2xl bg-goat-bot-message">
        <View className="px-4 py-2">
          <AppText className="font-semibold text-foreground">{title}</AppText>
          <AppText className="text-foreground-muted">
            {gt("Some waiting work couldn't be read.")}
          </AppText>
        </View>
        {stale}
      </View>
    );
  }
  const line = `${botOf(newest).name}: ${newest.text}`;
  const hiddenRows = open.total - open.asks.length;
  return (
    <View className="mx-4 my-2 overflow-hidden rounded-2xl bg-goat-bot-message">
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ expanded }}
        accessibilityLabel={
          open.staleRetry
            ? gt("{count} waiting for you, may be out of date. {line}", { count, line })
            : gt("{count} waiting for you. {line}", { count, line })
        }
        onPress={() => setExpanded((value) => !value)}
        className="min-h-[44px] flex-row items-center gap-2 px-4 py-2"
      >
        <AppText maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE} className="font-semibold text-foreground">{title}</AppText>
        <AppText numberOfLines={1} maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE} className="shrink text-foreground-muted">
          {line}
        </AppText>
        <View className="flex-1" />
        <AppText maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE} className="text-xs text-foreground-muted">{goatBotTime(newest.askedAt)}</AppText>
        <SymbolView
          name={expanded ? "chevron.up" : "chevron.down"}
          size={11}
          tintColorClassName="accent-icon-muted"
        />
      </Pressable>
      {stale}
      {expanded ? (
        <>
          {open.asks.map((ask) => {
            const bot = botOf(ask);
            const entry = bot.entry;
            return (
              <Pressable
                key={JSON.stringify([ask.taskId, ask.questionId ?? null, ask.requestId ?? null])}
                accessibilityRole="button"
                accessibilityLabel={`${bot.name}, ${goatBotTime(ask.askedAt)}: ${ask.text}`}
                accessibilityHint={entry ? gt("Opens the task") : undefined}
                accessibilityState={{ disabled: entry === null }}
                disabled={entry === null}
                onPress={entry ? () => props.onOpenAsk(entry, ask.taskId) : undefined}
                className="min-h-[44px] justify-center border-t border-border px-4 py-2"
              >
                <AppText className="text-foreground">
                  {bot.name} · {goatBotTime(ask.askedAt)}
                </AppText>
                <AppText numberOfLines={2} className="text-foreground-muted">
                  {ask.text}
                </AppText>
              </Pressable>
            );
          })}
          {hiddenRows > 0 ? (
            <AppText className="border-t border-border px-4 py-2 text-xs text-foreground-muted">
              {gt("Showing the newest {shown} of {total}.", { shown: open.asks.length, total: count })}
            </AppText>
          ) : null}
        </>
      ) : null}
    </View>
  );
}
