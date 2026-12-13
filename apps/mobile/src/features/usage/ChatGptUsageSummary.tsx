import { tryOpenExternalUrl } from "../../lib/openExternalUrl";
import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId } from "@goat2/contracts";
import { CHATGPT_USAGE_URL, collectExternalUsageLinks } from "@goat2/shared/usageLimits";
import { Pressable, View } from "react-native";
import { AppText as Text } from "../../components/ui/AppText";
import { ProviderIcon } from "../../components/ProviderIcon";
import { useSafeGT } from "../../i18n/safeGT";
import { environmentPresentations } from "../../state/presentation";

export function ChatGptUsageSummary({
  selectedEnvironmentIds,
}: {
  selectedEnvironmentIds: ReadonlySet<EnvironmentId> | null;
}) {
  const gt = useSafeGT();
  const presentations = useAtomValue(environmentPresentations.presentationsWithProvidersAtom);
  const selected =
    selectedEnvironmentIds === null
      ? presentations
      : new Map([...presentations].filter(([id]) => selectedEnvironmentIds.has(id)));
  const usage = collectExternalUsageLinks(selected).find((link) => link.url === CHATGPT_USAGE_URL);
  if (!usage) return null;
  return (
    <View className="gap-1">
      <View className="flex-row items-center justify-between gap-3">
        <View className="flex-row items-center gap-2">
          <ProviderIcon provider="codex" size={16} />
          <Text className="text-sm text-foreground">{gt("ChatGPT shared usage")}</Text>
        </View>
        <Pressable
          accessibilityRole="link"
          className="min-h-11 justify-center"
          onPress={() => void tryOpenExternalUrl(usage.url)}
        >
          <Text className="text-sm font-goat-medium text-primary">{gt("Manage usage")}</Text>
        </Pressable>
      </View>
      <Text className="text-xs text-foreground-muted">
        {gt("{accounts}. Open ChatGPT with the account you connected.", {
          accounts: usage.accounts.join(", "),
        })}
      </Text>
    </View>
  );
}
