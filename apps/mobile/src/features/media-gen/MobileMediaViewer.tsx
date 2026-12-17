import type { EnvironmentId } from "@goat2/contracts";
import type { MediaLibraryItem } from "@goat2/client";
import * as Clipboard from "expo-clipboard";
import { Image } from "expo-image";
import { useEffect, useRef, useState, type ComponentRef } from "react";
import { Alert, Pressable, ScrollView, View, useWindowDimensions } from "react-native";
import { AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";
import { Gesture, GestureDetector } from "react-native-gesture-handler";
import Animated, {
  Extrapolation,
  FadeIn,
  FadeOut,
  interpolate,
  ReduceMotion,
  runOnJS,
  useAnimatedStyle,
  useReducedMotion,
  useSharedValue,
  withSpring,
  withTiming,
  type SharedValue,
} from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { MediaVideoPlayer } from "../../components/MediaVideoPlayer";
import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { AppText } from "../../components/ui/AppText";
import { PEN_HTTP_HOST } from "../../connection/penHttpTunnel";
import { useSafeGT } from "../../i18n/safeGT";
import { useEnvironmentMediaUri } from "../../lib/environmentMediaUri";
import {
  formatMobileMediaModelLabel,
  formatMobileRatioDescriptor,
  type MobileMediaCapabilitiesLookup,
} from "./displayFormat";
import { MEDIA_STUDIO_MOTION, MEDIA_VIEWER_SPRING, mediaTimingConfig } from "./motion";
import { shareMobileMedia } from "./mobileMediaShare";

/** Pages kept mounted on each side of the open item; the rest are empty slots of the same width. */
const MOUNTED_NEIGHBOURS = 1;

/** Limits a pan so the zoomed image still covers its frame along one axis. */
export function clampZoomOffset(offset: number, scale: number, extent: number): number {
  "worklet";
  const limit = Math.max(0, (extent * (scale - 1)) / 2);
  return Math.min(limit, Math.max(-limit, offset));
}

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
  reduceMotion: boolean;
  dismissY: SharedValue<number>;
  onDismissImmediate: () => void;
  onZoomChange: (zoomed: boolean) => void;
}) {
  const gt = useSafeGT();
  const { item, reduceMotion, dismissY, onDismissImmediate } = props;
  const routed = useEnvironmentMediaUri(
    props.environmentId,
    item.url ? `http://${PEN_HTTP_HOST}${item.url}` : "",
    item.kind === "video" ? "video" : "image",
  );
  const scale = useSharedValue(1);
  const baseScale = useSharedValue(1);
  const offsetX = useSharedValue(0);
  const offsetY = useSharedValue(0);
  const startX = useSharedValue(0);
  const startY = useSharedValue(0);
  const frameHeight = useSharedValue(0);
  // Panning is only on while zoomed, so an unzoomed drag still pages the viewer.
  const [zoomed, setZoomed] = useState(false);
  const reportZoom = (next: boolean) => {
    setZoomed(next);
    props.onZoomChange(next);
  };
  const width = props.width;
  const pinch = Gesture.Pinch()
    .onUpdate((event) => {
      scale.value = Math.max(1, Math.min(4, baseScale.value * event.scale));
      offsetX.value = clampZoomOffset(offsetX.value, scale.value, width);
      offsetY.value = clampZoomOffset(offsetY.value, scale.value, frameHeight.value);
    })
    // Finalize also runs when the system cancels the pinch, so scale and zoom state never drift apart.
    .onFinalize(() => {
      const snapped = scale.value < 1.05 ? 1 : scale.value;
      baseScale.value = snapped;
      if (snapped === 1) {
        scale.value = reduceMotion ? 1 : withSpring(1, MEDIA_VIEWER_SPRING);
        offsetX.value = reduceMotion ? 0 : withSpring(0, MEDIA_VIEWER_SPRING);
        offsetY.value = reduceMotion ? 0 : withSpring(0, MEDIA_VIEWER_SPRING);
      }
      runOnJS(reportZoom)(snapped > 1);
    });
  const pan = Gesture.Pan()
    .enabled(zoomed)
    .averageTouches(true)
    .onStart(() => {
      startX.value = offsetX.value;
      startY.value = offsetY.value;
    })
    .onUpdate((event) => {
      offsetX.value = clampZoomOffset(startX.value + event.translationX, scale.value, width);
      offsetY.value = clampZoomOffset(
        startY.value + event.translationY,
        scale.value,
        frameHeight.value,
      );
    });
  const doubleTap = Gesture.Tap()
    .numberOfTaps(2)
    .onEnd(() => {
      const nextScale = scale.value > 1 ? 1 : 2;
      baseScale.value = nextScale;
      runOnJS(reportZoom)(nextScale > 1);
      if (reduceMotion) {
        scale.value = nextScale;
        offsetX.value = 0;
        offsetY.value = 0;
      } else {
        scale.value = withSpring(nextScale, MEDIA_VIEWER_SPRING);
        offsetX.value = withSpring(0, MEDIA_VIEWER_SPRING);
        offsetY.value = withSpring(0, MEDIA_VIEWER_SPRING);
      }
    });
  const dismissCommitted = useSharedValue(0);
  // Vertical pull-to-dismiss only activates while unzoomed (1 finger) and fails on horizontal paging swipes.
  const dismissPan = Gesture.Pan()
    .enabled(!zoomed)
    .maxPointers(1)
    .activeOffsetY([-12, 12])
    .failOffsetX([-12, 12])
    .onStart(() => {
      dismissCommitted.set(0);
    })
    .onUpdate((event) => {
      dismissY.set(event.translationY);
    })
    .onEnd((event) => {
      const shouldDismiss =
        Math.abs(event.translationY) > MEDIA_STUDIO_MOTION.dismissThresholdY ||
        Math.abs(event.velocityY) > MEDIA_STUDIO_MOTION.dismissVelocityY;
      if (shouldDismiss) {
        dismissCommitted.set(1);
        if (reduceMotion) {
          runOnJS(onDismissImmediate)();
        } else {
          const direction = event.translationY >= 0 ? 1 : -1;
          dismissY.set(
            withTiming(
              direction * 360,
              mediaTimingConfig(MEDIA_STUDIO_MOTION.disclosureExitMs),
              (finished) => {
                if (finished !== false) runOnJS(onDismissImmediate)();
              },
            ),
          );
        }
      }
    })
    .onFinalize(() => {
      if (dismissCommitted.value === 0) {
        dismissY.set(reduceMotion ? 0 : withSpring(0, MEDIA_VIEWER_SPRING));
      }
    });
  const animatedStyle = useAnimatedStyle(() => ({
    transform: [
      { translateX: offsetX.value },
      { translateY: offsetY.value },
      { scale: scale.value },
    ],
  }));
  return (
    <View
      style={{ width: props.width, flex: 1 }}
      className="items-center justify-center overflow-hidden"
      onLayout={(event) => {
        frameHeight.value = event.nativeEvent.layout.height;
      }}
    >
      {!item.url || (!routed.uri && !routed.loading) ? (
        <AppText className="text-sm text-white">{gt("Media unavailable")}</AppText>
      ) : routed.uri && item.kind === "video" ? (
        <GestureDetector gesture={dismissPan}>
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
        </GestureDetector>
      ) : routed.uri ? (
        <GestureDetector gesture={Gesture.Simultaneous(pinch, pan, doubleTap, dismissPan)}>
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
  readonly capabilities?: MobileMediaCapabilitiesLookup | null | undefined;
  readonly findItem: (id: string) => MediaLibraryItem | undefined;
  readonly onClose: () => void;
  readonly onToggleSaved: (item: MediaLibraryItem) => void;
  readonly onDelete: (item: MediaLibraryItem) => void;
  readonly onEdit: (item: MediaLibraryItem) => void;
  readonly onReuse: (item: MediaLibraryItem) => void;
}) {
  const gt = useSafeGT();
  const reduceMotion = Boolean(useReducedMotion());
  const { width: windowWidth } = useWindowDimensions();
  const insets = useSafeAreaInsets();
  // Edge to edge, landscape navigation bars and cutouts sit at the sides; pages fill what is left.
  const width = Math.max(0, windowWidth - insets.left - insets.right);
  const [selectedId, setSelectedId] = useState(props.initialId);
  const [info, setInfo] = useState(false);
  const [before, setBefore] = useState(false);
  const [copied, setCopied] = useState(false);
  // Keyed by the zoomed page, so deleting it or switching Before/After frees the pager again.
  const [zoomedKey, setZoomedKey] = useState<string | null>(null);
  const scroll = useRef<ComponentRef<typeof ScrollView>>(null);
  const copyTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const closingRef = useRef(false);
  const openProgress = useSharedValue(reduceMotion ? 1 : 0);
  const dismissY = useSharedValue(0);

  useEffect(() => {
    openProgress.set(
      reduceMotion ? 1 : withTiming(1, mediaTimingConfig(MEDIA_STUDIO_MOTION.disclosureMs)),
    );
  }, [openProgress, reduceMotion]);

  useEffect(
    () => () => {
      if (copyTimer.current) clearTimeout(copyTimer.current);
    },
    [],
  );

  const backdropStyle = useAnimatedStyle(() => {
    const dragFade = interpolate(
      Math.abs(dismissY.value),
      [0, MEDIA_STUDIO_MOTION.dismissBackdropRangeY],
      [1, 0.2],
      Extrapolation.CLAMP,
    );
    return { opacity: openProgress.value * dragFade };
  });

  const stageStyle = useAnimatedStyle(() => {
    const enterScale = interpolate(
      openProgress.value,
      [0, 1],
      [MEDIA_STUDIO_MOTION.viewerEnterScale, 1],
      Extrapolation.CLAMP,
    );
    const dragScale = interpolate(
      Math.abs(dismissY.value),
      [0, MEDIA_STUDIO_MOTION.dismissBackdropRangeY],
      [1, 1 - MEDIA_STUDIO_MOTION.dismissMaxScaleDrop],
      Extrapolation.CLAMP,
    );
    return {
      opacity: openProgress.value,
      transform: [{ translateY: dismissY.value }, { scale: enterScale * dragScale }],
    };
  });

  const chromeStyle = useAnimatedStyle(() => {
    const dragFade = interpolate(
      Math.abs(dismissY.value),
      [0, 120],
      [1, 0],
      Extrapolation.CLAMP,
    );
    return { opacity: openProgress.value * dragFade };
  });

  function finishClose() {
    if (closingRef.current) return;
    closingRef.current = true;
    props.onClose();
  }

  function requestClose() {
    if (closingRef.current) return;
    if (reduceMotion) {
      finishClose();
      return;
    }
    closingRef.current = true;
    openProgress.set(
      withTiming(
        0,
        mediaTimingConfig(MEDIA_STUDIO_MOTION.disclosureExitMs),
        (finished) => {
          if (finished !== false) runOnJS(props.onClose)();
        },
      ),
    );
  }

  const index = Math.max(
    0,
    props.items.findIndex((item) => item.id === selectedId),
  );
  const current = props.items[index];
  const source = current?.sourceItemId ? props.findItem(current.sourceItemId) : undefined;
  const mediaKey = (item: MediaLibraryItem) =>
    `${item.id}-${item.id === current?.id && before && source ? source.id : item.id}`;
  const currentKey = current ? mediaKey(current) : null;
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
  const currentModelLabel = current
    ? formatMobileMediaModelLabel(current.provider, current.model, props.capabilities)
    : "";
  const currentRatioDesc = current ? formatMobileRatioDescriptor(current.aspectRatio, gt) : null;
  const currentRatioLabel =
    current?.aspectRatio && currentRatioDesc
      ? `${current.aspectRatio} · ${currentRatioDesc}`
      : current?.aspectRatio;

  return (
    <AdaptiveSheetContainer
      layout="window"
      visible
      transparent
      animationType="none"
      onRequestClose={requestClose}
      statusBarTranslucent
      navigationBarTranslucent
    >
      <View className="flex-1">
        <Animated.View pointerEvents="none" className="absolute inset-0 bg-black" style={backdropStyle} />
        <View
          className="flex-1"
          style={{
            paddingTop: insets.top,
            paddingBottom: insets.bottom,
            paddingLeft: insets.left,
            paddingRight: insets.right,
          }}
        >
          <Animated.View style={chromeStyle} className="flex-row items-center justify-between px-2">
            <ViewerButton label={gt("Close")} icon="xmark" onPress={requestClose} />
            <ViewerButton
              label={gt("Info")}
              icon="info.circle"
              selected={info}
              onPress={() => setInfo(!info)}
            />
          </Animated.View>
          {source ? (
            <Animated.View style={chromeStyle} className="flex-row justify-center gap-2">
              <Pressable
                accessibilityRole="button"
                accessibilityState={{ selected: before }}
                onPress={() => {
                  setBefore(true);
                  setZoomedKey(null);
                }}
                className={before ? "rounded-lg bg-white/20 px-4 py-2 active:opacity-70" : "rounded-lg px-4 py-2 active:opacity-70"}
              >
                <AppText className="text-sm text-white">{gt("Before")}</AppText>
              </Pressable>
              <Pressable
                accessibilityRole="button"
                accessibilityState={{ selected: !before }}
                onPress={() => {
                  setBefore(false);
                  setZoomedKey(null);
                }}
                className={!before ? "rounded-lg bg-white/20 px-4 py-2 active:opacity-70" : "rounded-lg px-4 py-2 active:opacity-70"}
              >
                <AppText className="text-sm text-white">{gt("After")}</AppText>
              </Pressable>
            </Animated.View>
          ) : null}
          <Animated.View style={[{ flex: 1 }, stageStyle]}>
            <ScrollView
              ref={scroll}
              horizontal
              pagingEnabled
              scrollEnabled={currentKey === null || zoomedKey !== currentKey}
              showsHorizontalScrollIndicator={false}
              onMomentumScrollEnd={(event) => {
                const item =
                  width > 0
                    ? props.items[Math.round(event.nativeEvent.contentOffset.x / width)]
                    : undefined;
                if (item) {
                  setSelectedId(item.id);
                  setBefore(false);
                }
              }}
              className="flex-1"
              contentContainerStyle={{ flexGrow: 1 }}
            >
              {props.items.map((item, itemIndex) => {
                const key = mediaKey(item);
                return Math.abs(itemIndex - index) > MOUNTED_NEIGHBOURS ? (
                  <View key={key} style={{ width }} />
                ) : (
                  <ViewerMedia
                    key={key}
                    environmentId={props.environmentId}
                    item={item.id === current?.id && before && source ? source : item}
                    width={width}
                    active={item.id === current?.id}
                    reduceMotion={reduceMotion}
                    dismissY={dismissY}
                    onDismissImmediate={finishClose}
                    onZoomChange={(zoomed) =>
                      setZoomedKey((previous) =>
                        zoomed ? key : previous === key ? null : previous,
                      )
                    }
                  />
                );
              })}
            </ScrollView>
          </Animated.View>
          {info && current ? (
            <Animated.View
              entering={FadeIn.duration(160).reduceMotion(ReduceMotion.System)}
              exiting={FadeOut.duration(120).reduceMotion(ReduceMotion.System)}
              className="gap-1 px-4 py-3"
            >
              <AppText selectable numberOfLines={6} className="text-sm text-white">
                {current.prompt}
              </AppText>
              <AppText className="text-xs text-white/70">
                {[
                  currentModelLabel,
                  currentRatioLabel,
                  current.width && current.height
                    ? `${current.width} × ${current.height}`
                    : undefined,
                  new Date(current.createdAtMs).toLocaleDateString(),
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </AppText>
            </Animated.View>
          ) : null}
          {current ? (
            <Animated.View style={chromeStyle} className="flex-row items-center justify-around px-2">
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
            </Animated.View>
          ) : null}
        </View>
      </View>
    </AdaptiveSheetContainer>
  );
}
