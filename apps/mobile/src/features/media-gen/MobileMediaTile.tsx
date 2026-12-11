import { Image, Pressable, View } from "react-native";
import type { EnvironmentId } from "@goat2/contracts";
import { mediaAspect, type MediaLibraryItem } from "@goat2/client";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { PEN_HTTP_HOST } from "../../connection/penHttpTunnel";
import { useSafeGT } from "../../i18n/safeGT";
import { useEnvironmentMediaUri } from "../../lib/environmentMediaUri";

export function MobileMediaTile({ environmentId, item, onPress }: { readonly environmentId: EnvironmentId; readonly item: MediaLibraryItem; readonly onPress: () => void }) {
  const gt = useSafeGT();
  const path = item.kind === "image" ? item.thumbUrl ?? item.url : undefined;
  const media = useEnvironmentMediaUri(environmentId, path ? `http://${PEN_HTTP_HOST}${path}` : "");
  return (
    <Pressable accessibilityRole="button" accessibilityLabel={item.prompt || gt("Media")} onPress={onPress} testID={`media-tile-${item.id}`} className="mb-2 overflow-hidden rounded-xl bg-card-alt" style={{ aspectRatio: mediaAspect(item.aspectRatio, item.width, item.height) }}>
      {media.uri && path ? <Image source={{ uri: media.uri }} className="h-full w-full" resizeMode="cover" /> : null}
      {item.kind === "video" ? <View className="absolute inset-0 items-center justify-center bg-subtle-strong"><SymbolView name="play" size={28} tintColorClassName="accent-icon" />{item.durationMs != null ? <Text className="text-xs text-foreground">{gt("{seconds}s", { seconds: Math.round(item.durationMs / 1000) })}</Text> : null}</View> : null}
      {item.saved ? <View className="absolute right-2 top-2 rounded-full bg-card p-1"><SymbolView name="star.fill" size={14} tintColorClassName="accent-icon" /></View> : null}
    </Pressable>
  );
}
