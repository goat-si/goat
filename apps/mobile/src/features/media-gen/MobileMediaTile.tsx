import { useState } from "react";
import { Image, Pressable, View } from "react-native";
import Animated, {
  useAnimatedStyle,
  useReducedMotion,
  useSharedValue,
  withSpring,
  withTiming,
} from "react-native-reanimated";
import type { EnvironmentId } from "@goat2/contracts";
import { mediaAspect, type MediaLibraryItem } from "@goat2/client";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { PEN_HTTP_HOST } from "../../connection/penHttpTunnel";
import { useSafeGT } from "../../i18n/safeGT";
import { useEnvironmentMediaUri } from "../../lib/environmentMediaUri";
import { MEDIA_PRESS_SPRING, MEDIA_STUDIO_MOTION, mediaTimingConfig } from "./motion";

export function MobileMediaTile({
  environmentId,
  item,
  onPress,
}: {
  readonly environmentId: EnvironmentId;
  readonly item: MediaLibraryItem;
  readonly onPress: () => void;
}) {
  const gt = useSafeGT();
  const reduceMotion = useReducedMotion();
  const path = item.kind === "image" ? (item.thumbUrl ?? item.url) : undefined;
  const media = useEnvironmentMediaUri(environmentId, path ? `http://${PEN_HTTP_HOST}${path}` : "");
  const [loadedUri, setLoadedUri] = useState<string | null>(null);
  const pressScale = useSharedValue(1);
  const imageOpacity = useSharedValue(reduceMotion ? 1 : 0);

  const pressStyle = useAnimatedStyle(() => ({
    transform: [{ scale: pressScale.value }],
  }));

  const imageStyle = useAnimatedStyle(() => ({
    opacity: imageOpacity.value,
  }));

  function handleImageSettled(uri: string) {
    if (loadedUri !== uri) setLoadedUri(uri);
    imageOpacity.set(
      reduceMotion ? 1 : withTiming(1, mediaTimingConfig(MEDIA_STUDIO_MOTION.crossfadeMs)),
    );
  }

  return (
    <Animated.View style={pressStyle} className="mb-2">
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={item.prompt || gt("Media")}
        onPress={onPress}
        onPressIn={() => {
          if (!reduceMotion) {
            pressScale.set(withSpring(MEDIA_STUDIO_MOTION.tilePressScale, MEDIA_PRESS_SPRING));
          }
        }}
        onPressOut={() => {
          if (!reduceMotion) {
            pressScale.set(withSpring(1, MEDIA_PRESS_SPRING));
          }
        }}
        testID={`media-tile-${item.id}`}
        className="overflow-hidden rounded-xl bg-card-alt"
        style={{ aspectRatio: mediaAspect(item.aspectRatio, item.width, item.height) }}
      >
        {media.uri && path ? (
          <Animated.View style={imageStyle} className="h-full w-full">
            <Image
              source={{ uri: media.uri }}
              className="h-full w-full"
              resizeMode="cover"
              onLoad={() => handleImageSettled(media.uri!)}
              onError={() => handleImageSettled(media.uri!)}
            />
          </Animated.View>
        ) : null}
        {item.kind === "video" ? (
          <View className="absolute inset-0 items-center justify-center bg-subtle-strong">
            <SymbolView name="play" size={28} tintColorClassName="accent-icon" />
            {item.durationMs != null ? (
              <View className="mt-1 rounded-full bg-card px-2 py-0.5">
                <Text className="text-xs text-foreground">
                  {gt("{seconds}s", { seconds: Math.round(item.durationMs / 1000) })}
                </Text>
              </View>
            ) : null}
          </View>
        ) : null}
        {item.saved ? (
          <View className="absolute right-2 top-2 rounded-full bg-card p-1">
            <SymbolView name="star.fill" size={14} tintColorClassName="accent-icon" />
          </View>
        ) : null}
      </Pressable>
    </Animated.View>
  );
}
