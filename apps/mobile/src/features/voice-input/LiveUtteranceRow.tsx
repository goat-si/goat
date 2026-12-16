import type { LiveUtterance } from "@goat2/client/live-transcript";
import { memo } from "react";
import { Text, View } from "react-native";
import { useSafeGT } from "../../i18n/safeGT";

// Display only: iOS keeps a Hangul word whole but may break between a Latin word or number and
// the particle attached to it ("liveSpeech" / "와"). A word joiner keeps the pair on one line.
const keepParticle = (text: string) => text.replace(/([A-Za-z0-9)\]])(?=[가-힣])/gu, "$1\u2060");

function paragraphs(text: string, breaks: readonly number[]) {
  const parts: string[] = [];
  let from = 0;
  for (const at of breaks) {
    const part = text.slice(from, at).trim();
    if (part) parts.push(part);
    from = at;
  }
  const rest = text.slice(from).trim();
  if (rest) parts.push(rest);
  return parts;
}

/**
 * One utterance, one block. The person's words sit in a bubble at the end side, GOAT's are open
 * prose at the start side. Text is start-aligned, never truncated, and wraps by Korean word.
 */
export const LiveUtteranceRow = memo(function LiveUtteranceRow(props: {
  readonly item: LiveUtterance;
}) {
  const gt = useSafeGT();
  const { item } = props;
  if (!item.text) return null;
  const mine = item.role === "user";
  const open = item.state === "interim" || item.state === "streaming";
  const cut = item.state === "interrupted";
  const tone = mine
    ? "text-user-bubble-foreground"
    : cut || item.state === "incomplete"
      ? "text-foreground-secondary"
      : "text-foreground";
  const parts = mine ? [item.text] : paragraphs(item.text, item.paragraphBreaks);
  const body = parts.map((part, index) => (
    <Text
      key={index}
      lineBreakStrategyIOS="hangul-word"
      textBreakStrategy="highQuality"
      android_hyphenationFrequency="none"
      style={{ textAlign: "left" }}
      className={"text-base leading-6 " + tone + (mine && open ? " opacity-70" : "")}
    >
      {keepParticle(part)}
      {!mine && open && index === parts.length - 1 ? (
        <Text className="text-foreground-muted">{" •"}</Text>
      ) : null}
    </Text>
  ));
  return (
    <View
      accessible
      accessibilityLabel={(mine ? gt("You said") : gt("GOAT said")) + ": " + item.text}
      className={mine ? "max-w-[86%] self-end rounded-2xl bg-user-bubble px-4 py-2.5" : "gap-2 self-stretch"}
    >
      {body}
      {cut ? (
        <View className="mt-1 self-start rounded-full bg-subtle px-2 py-0.5">
          <Text className="text-xs text-foreground-muted">{gt("interrupted")}</Text>
        </View>
      ) : null}
    </View>
  );
});
