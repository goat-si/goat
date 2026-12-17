import type { BotPackageExportResult, BotProfile } from "@goat2/contracts";
import { botPackageFileName } from "@goat2/contracts";
import { useState } from "react";
import { Pressable, ScrollView, Text, View } from "react-native";
import { AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";

import { useSafeGT } from "../../i18n/safeGT";
import { shareGeneratedAttachment } from "../../lib/attachmentDownload";
import { MobileSheetSafeArea } from "./MobileSheetSafeArea";

export function MobileBotPackageSheet({
  bot,
  result,
  close,
  canShare,
}: {
  readonly bot: BotProfile;
  readonly result: BotPackageExportResult | string | null;
  readonly close: () => void;
  readonly canShare: () => boolean;
}) {
  const gt = useSafeGT();
  const [sharing, setSharing] = useState(false);
  const [error, setError] = useState<string>();
  const save = (contents: string) => {
    if (sharing || !canShare()) return;
    setSharing(true);
    setError(undefined);
    void Promise.resolve()
      .then(() =>
        shareGeneratedAttachment({
          bytes: new TextEncoder().encode(contents),
          attachment: { name: botPackageFileName(bot.name), mimeType: "application/json" },
          signal: new AbortController().signal,
        }),
      )
      .then((shared) => {
        if (!shared) setError(gt("File sharing is unavailable on this device."));
      })
      .catch(() => setError(gt("Could not share the package. Try again.")))
      .finally(() => setSharing(false));
  };

  return (
    <AdaptiveSheetContainer
      className="flex-1 bg-screen"
      visible
      statusBarTranslucent
      navigationBarTranslucent
      presentationStyle="pageSheet"
      onRequestClose={close}
    >
      <MobileSheetSafeArea>
        <View className="flex-1 gap-3 bg-screen px-5 pb-5 pt-6">
        <Text accessibilityRole="header" className="font-goat-semibold text-xl text-foreground">
          {gt("Share {name}", { name: bot.name })}
        </Text>
        <ScrollView className="flex-1" contentContainerClassName="gap-3">
          {result === null ? (
            <Text className="text-foreground-muted">{gt("Preparing package…")}</Text>
          ) : typeof result === "string" ? (
            <Text accessibilityRole="alert" className="text-danger-foreground">
              {result}
            </Text>
          ) : result.status === "blocked" ? (
            <>
              <Text accessibilityRole="alert" className="text-danger-foreground">
                {gt(
                  "Export blocked. Edit these fields to remove possible secrets, then try again.",
                )}
              </Text>
              {result.fields.map((field) => (
                <Text key={field} className="text-foreground">
                  {field}
                </Text>
              ))}
            </>
          ) : (
            <>
              <Text className="text-foreground-muted">
                {gt("Review the setup before sharing the package.")}
              </Text>
              <Text selectable className="font-mono text-foreground">
                {result.contents}
              </Text>
            </>
          )}
          {error !== undefined && (
            <Text accessibilityRole="alert" className="text-danger-foreground">
              {error}
            </Text>
          )}
        </ScrollView>
        <View className="flex-row justify-end gap-4">
          <Pressable
            accessibilityRole="button"
            onPress={close}
            disabled={sharing}
            className="min-h-[44px] justify-center px-3"
          >
            <Text className="text-foreground">{gt("Close")}</Text>
          </Pressable>
          {typeof result === "object" && result?.status === "ready" && (
            <Pressable
              accessibilityRole="button"
              onPress={() => save(result.contents)}
              disabled={sharing}
              className="min-h-[44px] justify-center px-3"
            >
              <Text className="font-goat-semibold text-primary-text">{gt("Share package")}</Text>
            </Pressable>
          )}
        </View>
        </View>
      </MobileSheetSafeArea>
    </AdaptiveSheetContainer>
  );
}
