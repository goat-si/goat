import type { BotProposalCard, ChannelResolveBotProposalInput } from "@goat2/contracts";
import { useState } from "react";
import { Alert, Pressable, Text, View } from "react-native";

import { useSafeGT } from "../../i18n/safeGT";

export function GoatBotProposalCard({
  card,
  resolve,
}: {
  readonly card: BotProposalCard;
  readonly resolve?:
    | ((input: ChannelResolveBotProposalInput) => Promise<string | null>)
    | undefined;
}) {
  const gt = useSafeGT();
  const [saving, setSaving] = useState(false);
  const [settled, setSettled] = useState<"accepted" | "dismissed">();
  const [now] = useState(Date.now);
  const expired = Date.parse(card.expiresAt) <= now;
  const status = settled ?? card.status;
  async function submit(accept: boolean) {
    if (!resolve) return;
    setSaving(true);
    const failure = await resolve({ proposalId: card.proposalId, accept }).finally(() =>
      setSaving(false),
    );
    if (failure === null) setSettled(accept ? "accepted" : "dismissed");
    else Alert.alert(gt("Couldn't resolve proposal"), failure);
  }
  return (
    <View className="my-2 gap-3 rounded-xl border border-border bg-card p-4">
      <Text accessibilityRole="header" className="font-semibold text-foreground">
        {card.fields.avatar} {card.fields.name}
      </Text>
      {card.fields.purpose ? <Text className="text-foreground">{card.fields.purpose}</Text> : null}
      <Text className="text-foreground-muted">{card.fields.why}</Text>
      {card.fields.instructions ? (
        <View>
          <Text className="font-semibold text-foreground">{gt("Instructions")}</Text>
          <Text className="text-foreground">{card.fields.instructions}</Text>
        </View>
      ) : null}
      {status === "pending" && !expired && resolve ? (
        <View className="flex-row gap-3">
          <Pressable
            accessibilityRole="button"
            disabled={saving}
            onPress={() => void submit(true)}
            className="min-h-[44px] justify-center rounded-lg bg-primary px-4"
          >
            <Text className="font-semibold text-primary-foreground">{gt("Accept")}</Text>
          </Pressable>
          <Pressable
            accessibilityRole="button"
            disabled={saving}
            onPress={() => void submit(false)}
            className="min-h-[44px] justify-center rounded-lg border border-border px-4"
          >
            <Text className="font-semibold text-foreground">{gt("Dismiss")}</Text>
          </Pressable>
        </View>
      ) : (
        <Text accessibilityLiveRegion="polite" className="text-foreground-muted">
          {status === "accepted"
            ? gt("Accepted")
            : status === "dismissed"
              ? gt("Dismissed")
              : expired
                ? gt("Expired")
                : gt("Awaiting review")}
        </Text>
      )}
    </View>
  );
}
