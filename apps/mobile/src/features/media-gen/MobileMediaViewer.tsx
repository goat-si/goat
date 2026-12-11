import type { EnvironmentId } from "@goat2/contracts";
import type { MediaLibraryItem } from "@goat2/client";
import * as Clipboard from "expo-clipboard";
import { Image } from "expo-image";
import { useEffect, useRef, useState, type ComponentRef } from "react";
import { Alert, Modal, Pressable, ScrollView, View, useWindowDimensions } from "react-native";
import { Gesture, GestureDetector } from "react-native-gesture-handler";
import Animated, { useAnimatedStyle, useSharedValue } from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { MediaVideoPlayer } from "../../components/MediaVideoPlayer";
import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { AppText } from "../../components/ui/AppText";
import { PEN_HTTP_HOST } from "../../connection/penHttpTunnel";
import { useSafeGT } from "../../i18n/safeGT";
import { useEnvironmentMediaUri } from "../../lib/environmentMediaUri";
import { shareMobileMedia } from "./mobileMediaShare";

function ViewerButton(props: {
  label: string;
  icon: AppSymbolName;
  onPress: () => void;
  selected?: boolean;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={props.label}
      accessibilityState={{ selected: props.selected }}
      onPress={props.onPress}
      className="h-12 min-w-12 items-center justify-center active:opacity-70"
    >
      <SymbolView name={props.icon} size={22} tintColor="white" type="monochrome" />
    </Pressable>
  );
}

function ViewerMedia(props: {
  environmentId: EnvironmentId;
  item: MediaLibraryItem;
  width: number;
  active: boolean;
}) {
  const gt = useSafeGT();
  const { item } = props;
  const routed = useEnvironmentMediaUri(
    props.environmentId,
    item.url ? `http://${PEN_HTTP_HOST}${item.url}` : "",
    item.kind === "video" ? "video" : "image",
  );
  const scale = useSharedValue(1);
  const baseScale = useSharedValue(1);
  const pinch = Gesture.Pinch()
    .onUpdate((event) => {
      scale.value = Math.max(1, Math.min(4, baseScale.value * event.scale));
    })
    .onEnd(() => {
      baseScale.value = scale.value;
    });
  const doubleTap = Gesture.Tap()
    .numberOfTaps(2)
    .onEnd(() => {
      scale.value = scale.value > 1 ? 1 : 2;
      baseScale.value = scale.value;
    });
  const animatedStyle = useAnimatedStyle(() => ({ transform: [{ scale: scale.value }] }));
  return (
    <View
      style={{ width: props.width, flex: 1 }}
      className="items-center justify-center overflow-hidden"
    >
      {!item.url || (!routed.uri && !routed.loading) ? (
        <AppText className="text-sm text-white">{gt("Media unavailable")}</AppText>
      ) : routed.uri && item.kind === "video" ? (
        <View className="w-full flex-1">
          <MediaVideoPlayer
            uri={routed.uri}
            name={item.fileName}
            thumbnailKey={item.id}
            expanded
            visible={props.active}
            paused={!props.active}
          />
        </View>
      ) : routed.uri ? (
        <GestureDetector gesture={Gesture.Simultaneous(pinch, doubleTap)}>
          <Animated.View style={[{ width: "100%", height: "100%" }, animatedStyle]}>
            <Image
              source={{ uri: routed.uri }}
              contentFit="contain"
              style={{ width: "100%", height: "100%" }}
            />
          </Animated.View>
        </GestureDetector>
      ) : (
        <AppText className="text-sm text-white">{gt("Loading")}</AppText>
      )}
    </View>
  );
}

export function MobileMediaViewer(props: {
  readonly environmentId: EnvironmentId;
  readonly items: ReadonlyArray<MediaLibraryItem>;
  readonly initialId: string;
  readonly findItem: (id: string) => MediaLibraryItem | undefined;
  readonly onClose: () => void;
  readonly onToggleSaved: (item: MediaLibraryItem) => void;
  readonly onDelete: (item: MediaLibraryItem) => void;
  readonly onEdit: (item: MediaLibraryItem) => void;
  readonly onReuse: (item: MediaLibraryItem) => void;
}) {
  const gt = useSafeGT();
  const { width } = useWindowDimensions();
  const insets = useSafeAreaInsets();
  const [selectedId, setSelectedId] = useState(props.initialId);
  const [info, setInfo] = useState(false);
  const [before, setBefore] = useState(false);
  const [copied, setCopied] = useState(false);
  const scroll = useRef<ComponentRef<typeof ScrollView>>(null);
  const copyTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(
    () => () => {
      if (copyTimer.current) clearTimeout(copyTimer.current);
    },
    [],
  );
  const index = Math.max(
    0,
    props.items.findIndex((item) => item.id === selectedId),
  );
  const current = props.items[index];
  const source = current?.sourceItemId ? props.findItem(current.sourceItemId) : undefined;
  useEffect(() => {
    scroll.current?.scrollTo({ x: index * width, animated: false });
  }, [index, width]);
  function showError() {
    Alert.alert(gt("Unable to share"), gt("Please try again."));
  }
  function remove() {
    if (!current) return;
    Alert.alert(gt("Delete media?"), gt("This cannot be undone."), [
      { text: gt("Cancel"), style: "cancel" },
      {
        text: gt("Delete"),
        style: "destructive",
        onPress: () => {
          const next = props.items[index + 1] ?? props.items[index - 1];
          props.onDelete(current);
          setBefore(false);
          if (next) setSelectedId(next.id);
          else props.onClose();
        },
      },
    ]);
  }
  return (
    <Modal visible animationType="fade" onRequestClose={props.onClose} statusBarTranslucent>
      <View
        className="flex-1 bg-black"
        style={{ paddingTop: insets.top, paddingBottom: insets.bottom }}
      >
        <View className="flex-row items-center justify-between px-2">
          <ViewerButton label={gt("Close")} icon="xmark" onPress={props.onClose} />
          <ViewerButton
            label={gt("Info")}
            icon="info.circle"
            selected={info}
            onPress={() => setInfo(!info)}
          />
        </View>
        {source ? (
          <View className="flex-row justify-center gap-2">
            <Pressable
              accessibilityRole="button"
              accessibilityState={{ selected: before }}
              onPress={() => setBefore(true)}
              className={before ? "rounded-lg bg-white/20 px-4 py-2" : "rounded-lg px-4 py-2"}
            >
              <AppText className="text-sm text-white">{gt("Before")}</AppText>
            </Pressable>
            <Pressable
              accessibilityRole="button"
              accessibilityState={{ selected: !before }}
              onPress={() => setBefore(false)}
              className={!before ? "rounded-lg bg-white/20 px-4 py-2" : "rounded-lg px-4 py-2"}
            >
              <AppText className="text-sm text-white">{gt("After")}</AppText>
            </Pressable>
          </View>
        ) : null}
        <ScrollView
          ref={scroll}
          horizontal
          pagingEnabled
          showsHorizontalScrollIndicator={false}
          onMomentumScrollEnd={(event) => {
            const item = props.items[Math.round(event.nativeEvent.contentOffset.x / width)];
            if (item) {
              setSelectedId(item.id);
              setBefore(false);
            }
          }}
          className="flex-1"
          contentContainerStyle={{ flexGrow: 1 }}
        >
          {props.items.map((item) => (
            <ViewerMedia
              key={`${item.id}-${item.id === current?.id && before && source ? source.id : item.id}`}
              environmentId={props.environmentId}
              item={item.id === current?.id && before && source ? source : item}
              width={width}
              active={item.id === current?.id}
            />
          ))}
        </ScrollView>
        {info && current ? (
          <View className="gap-1 px-4 py-3">
            <AppText selectable numberOfLines={6} className="text-sm text-white">
              {current.prompt}
            </AppText>
            <AppText className="text-xs text-white/70">
              {[
                current.model,
                current.aspectRatio,
                current.width && current.height
                  ? `${current.width} × ${current.height}`
                  : undefined,
                new Date(current.createdAtMs).toLocaleDateString(),
              ]
                .filter(Boolean)
                .join(" · ")}
            </AppText>
          </View>
        ) : null}
        {current ? (
          <View className="flex-row items-center justify-around px-2">
            <ViewerButton
              label={gt("Share")}
              icon="square.and.arrow.up"
              onPress={() => {
                void shareMobileMedia(props.environmentId, current).catch(showError);
              }}
            />
            <ViewerButton
              label={gt("Favorite")}
              icon={current.saved ? "star.fill" : "star"}
              selected={current.saved}
              onPress={() => props.onToggleSaved(current)}
            />
            {current.kind === "image" ? (
              <ViewerButton
                label={gt("Edit")}
                icon="square.and.pencil"
                onPress={() => props.onEdit(current)}
              />
            ) : null}
            <ViewerButton
              label={gt("Reuse")}
              icon="repeat"
              onPress={() => props.onReuse(current)}
            />
            <ViewerButton
              label={copied ? gt("Copied") : gt("Copy")}
              icon={copied ? "checkmark" : "doc.on.doc"}
              onPress={() => {
                void Clipboard.setStringAsync(current.prompt)
                  .then(() => {
                    setCopied(true);
                    if (copyTimer.current) clearTimeout(copyTimer.current);
                    copyTimer.current = setTimeout(() => setCopied(false), 1500);
                  })
                  .catch(() => Alert.alert(gt("Unable to copy"), gt("Please try again.")));
              }}
            />
            <ViewerButton label={gt("Delete")} icon="trash" onPress={remove} />
          </View>
        ) : null}
      </View>
    </Modal>
  );
}
