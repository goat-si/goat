import { normalizeBotAvatarCrop, sanitizeBotAvatarPath } from "@goat2/bot-face/shapes";
import type { EnvironmentId } from "@goat2/contracts";
import {
  FACE_MOTION_RANK,
  GOAT_BOT_HEAD_EYES_ORIGIN,
  GOAT_BOT_HEAD_PATH,
  GOAT_BOT_HEAD_SLEEP_MARK_PATH,
  GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH,
  GOAT_BOT_HEAD_STROKE_WIDTH,
  GOAT_BOT_HEAD_VIEWBOX,
  goatBotAvatarSignal,
  goatBotFaceLabel,
  type GoatBotAvatarSignal,
  type GoatBotAccent,
  type FaceMotion,
  type GoatBotFaceInput,
  type GoatBotFaceState,
} from "@goat2/client-runtime/goatBot";
import { lazy, Suspense, useCallback, useEffect, useId, useState } from "react";
import {
  Animated as NativeAnimated,
  Easing,
  Image,
  Pressable,
  StyleSheet,
  Text,
  View,
  useAnimatedValue,
  useWindowDimensions,
} from "react-native";
import Animated, { FadeIn, ReduceMotion } from "react-native-reanimated";
import Svg, { Defs, Ellipse, Path, RadialGradient, Stop } from "react-native-svg";
import { useResolveClassNames } from "uniwind";

import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import { isDarkThemeColor } from "../../lib/mobileTheme";
import { MOBILE_CHROME_MAX_FONT_SCALE } from "../../lib/typography";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import { goatBotPicture, goatBotPictureFontSize } from "./goatBotAvatarPicture";
import {
  GOAT_BOT_3D_MATERIAL,
  GOAT_BOT_EYE_LEFT_ORIGIN,
  GOAT_BOT_EYE_RIGHT_ORIGIN,
  GOAT_BOT_UNIFIED_CONTOUR,
  goatBotSplitHeadArt,
  projectSphericalEyeFrame,
  type SingleEyeArt,
} from "./goatBotFace3d";
import { goatBotSleepingAccent } from "./goatBotSleepingAccent";
import { MobileBotFacePreset, mobileBotShape } from "./MobileBotFacePreset";
import { directMobileBotAvatarUri, hasMobileBotAvatarImage } from "./mobileBotAvatarPath";
import { useMobileGoatBotFace, useMobileGoatBotFaceMotion } from "./useMobileGoatBotFace";

const LazyMobileBotAvatarImageBridge = lazy(async () => ({
  default: (await import("./MobileBotAvatarImageBridge")).MobileBotAvatarImageBridge,
}));

const FACE_ENTERING = FadeIn.duration(150).reduceMotion(ReduceMotion.System);
/** The head spans 20 grid units of its viewBox. */
const FACE_UNITS = 20;
const STILL_FRAMES = [
  { at: 0, x: 0, y: 0, scaleY: 1 },
  { at: 1, x: 0, y: 0, scaleY: 1 },
] as const;
const STILL_BODY_FRAMES = [
  { at: 0, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
  { at: 1, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
] as const;

function EyeLayerSvg(props: {
  readonly size: number;
  readonly eye: SingleEyeArt;
  readonly eyeColor: string;
}) {
  if (props.eye.eyes === "" && props.eye.strokes === "") return null;
  return (
    <Svg width={props.size} height={props.size} viewBox={GOAT_BOT_HEAD_VIEWBOX}>
      {props.eye.eyes === "" ? null : <Path d={props.eye.eyes} fill={props.eyeColor} />}
      {props.eye.strokes === "" ? null : (
        <Path
          d={props.eye.strokes}
          fill="none"
          stroke={props.eyeColor}
          strokeWidth={GOAT_BOT_HEAD_STROKE_WIDTH}
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      )}
    </Svg>
  );
}

/**
 * The bot's unified seamless 3D obsidian (Light) / porcelain (Dark) head with independent left/right
 * eye layers driven by React Native's native driver (`useNativeDriver: true`, zero Reanimated infinite
 * loops; see docs/MOTION.md §1–§2). `<= 20px` surfaces keep the crisp flat `GOAT_BOT_HEAD_PATH`.
 */
export function GoatBotFace(props: {
  readonly state: GoatBotFaceState;
  readonly size: number;
  /** The outer avatar slot size when wrapped, so hero ground contact triggers cleanly at >= 56px. */
  readonly outerSize?: number | undefined;
  /** The eye motion this face runs now; null holds it still. */
  readonly motion?: FaceMotion | null;
}) {
  // Fade only on a change, never when the face first appears.
  const [firstState] = useState(props.state);
  const [changed, setChanged] = useState(false);
  if (!changed && props.state !== firstState) setChanged(true);
  const idPrefix = useId().replaceAll(":", "");
  const screenBg = useResolveClassNames("bg-screen")?.backgroundColor;
  const isDark = typeof screenBg === "string" && isDarkThemeColor(screenBg);
  const material = isDark ? GOAT_BOT_3D_MATERIAL.dark : GOAT_BOT_3D_MATERIAL.light;
  const effectiveSize = props.outerSize ?? props.size;
  const useFlatCompact = props.size <= 20;
  const showHeroGround = !useFlatCompact && effectiveSize >= 56;
  const domeGradientId = `${idPrefix}-g3d-dome`;
  const sheenGradientId = `${idPrefix}-g3d-sheen`;
  const groundGradientId = `${idPrefix}-g3d-ground`;

  const art = goatBotSplitHeadArt(props.state);
  const motion = props.motion ?? null;
  const progress = useAnimatedValue(0);
  // oxlint-disable-next-line goat/react-effect-budget -- drives the eyes' native-driver loop while this face holds the motion
  useEffect(() => {
    progress.setValue(0);
    if (motion === null) return;
    const loop = NativeAnimated.loop(
      NativeAnimated.timing(progress, {
        toValue: 1,
        duration: motion.cycleMs,
        easing: Easing.linear,
        useNativeDriver: true,
      }),
    );
    loop.start();
    return () => loop.stop();
  }, [motion, progress]);

  const frames = motion?.frames ?? STILL_FRAMES;
  const inputRange = frames.map((frame) => frame.at);
  const leftProjected = frames.map((frame) => projectSphericalEyeFrame(frame.x, -1, props.size));
  const rightProjected = frames.map((frame) => projectSphericalEyeFrame(frame.x, 1, props.size));
  const leftTranslateX = progress.interpolate({
    inputRange,
    outputRange: leftProjected.map((p) => p.translateX),
  });
  const leftScaleX = progress.interpolate({
    inputRange,
    outputRange: leftProjected.map((p) => p.scaleX),
  });
  const rightTranslateX = progress.interpolate({
    inputRange,
    outputRange: rightProjected.map((p) => p.translateX),
  });
  const rightScaleX = progress.interpolate({
    inputRange,
    outputRange: rightProjected.map((p) => p.scaleX),
  });
  const accentTranslateX = progress.interpolate({
    inputRange,
    outputRange: frames.map((frame) => (frame.x * props.size) / FACE_UNITS),
  });
  const translateY = progress.interpolate({
    inputRange,
    outputRange: frames.map((frame) => ((frame.y ?? 0) * props.size) / FACE_UNITS),
  });
  const scaleY = progress.interpolate({
    inputRange,
    outputRange: frames.map((frame) => frame.scaleY),
  });
  const bodyFrames = motion?.bodyFrames && motion.bodyFrames.length >= 2 ? motion.bodyFrames : STILL_BODY_FRAMES;
  const bodyInput = bodyFrames.map((frame) => frame.at);
  const bodyTx = progress.interpolate({
    inputRange: bodyInput,
    outputRange: bodyFrames.map((frame) => (frame.tx * props.size) / FACE_UNITS),
  });
  const bodyTy = progress.interpolate({
    inputRange: bodyInput,
    outputRange: bodyFrames.map((frame) => (frame.ty * props.size) / FACE_UNITS),
  });
  const bodyRotate = progress.interpolate({
    inputRange: bodyInput,
    outputRange: bodyFrames.map((frame) => `${frame.rotateDeg}deg`),
  });
  const bodyScaleX = progress.interpolate({
    inputRange: bodyInput,
    outputRange: bodyFrames.map((frame) => frame.scaleX),
  });
  const bodyScaleY = progress.interpolate({
    inputRange: bodyInput,
    outputRange: bodyFrames.map((frame) => frame.scaleY),
  });

  return (
    <Animated.View key={props.state} entering={changed ? FACE_ENTERING : undefined}>
      <View style={{ width: props.size, height: props.size }}>
        {showHeroGround ? (
          <Svg
            pointerEvents="none"
            style={StyleSheet.absoluteFill}
            width={props.size}
            height={props.size}
            viewBox={GOAT_BOT_HEAD_VIEWBOX}
          >
            <Defs>
              <RadialGradient id={groundGradientId} cx="50%" cy="50%" r="50%">
                <Stop offset="0%" stopColor={material.ground} stopOpacity={material.groundOpacity} />
                <Stop offset="100%" stopColor={material.ground} stopOpacity={0} />
              </RadialGradient>
            </Defs>
            <Ellipse cx="12" cy="20.4" rx="5.8" ry="1.15" fill={`url(#${groundGradientId})`} />
          </Svg>
        ) : null}
        <NativeAnimated.View
          pointerEvents="none"
          style={[
            StyleSheet.absoluteFill,
            motion?.bodyFrames
              ? {
                  transform: [
                    { translateX: bodyTx },
                    { translateY: bodyTy },
                    { rotate: bodyRotate },
                    { scaleX: bodyScaleX },
                    { scaleY: bodyScaleY },
                  ],
                }
              : undefined,
          ]}
        >
          <Svg
            style={StyleSheet.absoluteFill}
            width={props.size}
            height={props.size}
            viewBox={GOAT_BOT_HEAD_VIEWBOX}
          >
            {useFlatCompact ? (
              <Path d={GOAT_BOT_HEAD_PATH} fill={material.flat} />
            ) : (
              <>
                <Defs>
                  <RadialGradient
                    id={domeGradientId}
                    cx="38%"
                    cy="30%"
                    r="68%"
                    fx="36%"
                    fy="26%"
                  >
                    <Stop offset="0%" stopColor={material.velvetHi} />
                    <Stop offset="48%" stopColor={material.velvetMid} />
                    <Stop offset="100%" stopColor={material.velvetCore} />
                  </RadialGradient>
                  <RadialGradient id={sheenGradientId} cx="62%" cy="86%" r="54%">
                    <Stop offset="0%" stopColor={material.sheen} stopOpacity={material.sheenOpacity} />
                    <Stop offset="100%" stopColor={material.sheen} stopOpacity={0} />
                  </RadialGradient>
                </Defs>
                <Path d={GOAT_BOT_UNIFIED_CONTOUR} fill={`url(#${domeGradientId})`} />
                <Path d={GOAT_BOT_UNIFIED_CONTOUR} fill={`url(#${sheenGradientId})`} />
              </>
            )}
            {art.sleepMark ? (
              <Path
                d={GOAT_BOT_HEAD_SLEEP_MARK_PATH}
                fill="none"
                stroke={material.flat}
                strokeWidth={GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH}
                strokeLinecap="round"
                strokeLinejoin="round"
              />
            ) : null}
          </Svg>
          {/* Independent left & right eye compositor layers for spherical foreshortening (docs/MOTION.md §2.1). */}
          <NativeAnimated.View
            testID="goat-bot-eye-l"
            pointerEvents="none"
            style={[
              StyleSheet.absoluteFill,
              {
                opacity: art.eyesOpacity ?? 1,
                transformOrigin: GOAT_BOT_EYE_LEFT_ORIGIN,
                transform: [
                  { translateX: leftTranslateX },
                  { translateY },
                  { scaleX: leftScaleX },
                  { scaleY },
                ],
              },
            ]}
          >
            <EyeLayerSvg size={props.size} eye={art.left} eyeColor={material.eye} />
          </NativeAnimated.View>
          <NativeAnimated.View
            testID="goat-bot-eye-r"
            pointerEvents="none"
            style={[
              StyleSheet.absoluteFill,
              {
                opacity: art.eyesOpacity ?? 1,
                transformOrigin: GOAT_BOT_EYE_RIGHT_ORIGIN,
                transform: [
                  { translateX: rightTranslateX },
                  { translateY },
                  { scaleX: rightScaleX },
                  { scaleY },
                ],
              },
            ]}
          >
            <EyeLayerSvg size={props.size} eye={art.right} eyeColor={material.eye} />
          </NativeAnimated.View>
          {art.accent ? (
            <NativeAnimated.View
              pointerEvents="none"
              style={[
                StyleSheet.absoluteFill,
                {
                  transformOrigin: GOAT_BOT_HEAD_EYES_ORIGIN,
                  transform: [{ translateX: accentTranslateX }, { translateY }],
                },
              ]}
            >
              <Svg width={props.size} height={props.size} viewBox={GOAT_BOT_HEAD_VIEWBOX}>
                <Path
                  d={art.accent}
                  fill="none"
                  stroke={material.eye}
                  strokeWidth={1.05}
                  strokeLinecap="round"
                />
              </Svg>
            </NativeAnimated.View>
          ) : null}
        </NativeAnimated.View>
      </View>
    </Animated.View>
  );
}

/**
 * The waiting dot keeps clear of the head's ear in a small circle: web's share of the circle, 6 to
 * 10 px, and a pixel out on the corner below 32 px, where the ear nearly reaches the edge. Its ring,
 * in the colour behind the avatar, is drawn outside that fill so it parts the dot from any accent.
 * Above 40 px the box corner is far off the circle, so the dot sits on the edge at 45 degrees.
 */
function waitingDotStyle(circle: number) {
  const size = Math.min(10, Math.max(6, Math.round(circle * 0.28)));
  const ring = circle < 32 ? 1 : 1.5;
  const outer = size + ring * 2;
  const edge = circle > 40 ? (circle / 2) * (1 - Math.SQRT1_2) - outer / 2 : null;
  const out = circle < 32 ? -1 : 0;
  return {
    width: outer,
    height: outer,
    borderWidth: ring,
    top: edge ?? out - ring,
    right: edge ?? out - ring,
  };
}

/** What the avatar sits on, so the waiting dot's ring matches it. */
type GoatBotAvatarSurface = "screen" | "selected" | "chip";

const DOT_RING: Record<GoatBotAvatarSurface, string> = {
  screen: "border-screen",
  selected: "border-thread-selected",
  chip: "border-goat-bot-message",
};

const SURFACE_FILL: Record<GoatBotAvatarSurface, string> = {
  screen: "bg-screen",
  selected: "bg-thread-selected",
  chip: "bg-goat-bot-message",
};

const RING: Record<NonNullable<GoatBotAvatarSignal["ring"]>, string> = {
  active: "border-primary",
  failed: "border-danger-foreground",
  finished: "border-adaptive-emerald-600-400",
};

function avatarCropRadius(crop: string | null | undefined, size: number): number {
  const normalized = normalizeBotAvatarCrop(crop);
  if (normalized === "square") return Math.max(2, Math.round(size * 0.08));
  if (normalized === "rounded") return Math.max(4, Math.round(size * 0.24));
  return size / 2;
}

interface GoatBotFaceAvatarProps {
  readonly state: GoatBotFaceState;
  readonly size: number;
  readonly motion?: FaceMotion | null;
  /** The bot's profile avatar; an emoji replaces the drawn face. */
  readonly emoji?: string | null | undefined;
  /** A resolved custom avatar image URI (local file/data or Pen-cached image). */
  readonly imageUri?: string | null | undefined;
  /** Unresolved host-managed avatar path (`/api/bots/avatars/...`) resolved only when set. */
  readonly avatarImageUrl?: string | null | undefined;
  /** Owning environment used to resolve `avatarImageUrl` over Pen when needed. */
  readonly avatarEnvironmentId?: EnvironmentId | null | undefined;
  readonly avatarSessionThreadId?: string | null | undefined;
  /** Crop framing (`circle` | `rounded` | `square`). */
  readonly imageCrop?: string | null | undefined;
  /** A member's color fills its circle, with text that reads on it. */
  readonly accent?: GoatBotAccent | null | undefined;
  /** The surface behind the avatar; the screen when absent. */
  readonly surface?: GoatBotAvatarSurface;
  readonly hideWaitingDot?: boolean;
}

/**
 * The bot's avatar: a custom uploaded/generated image when set, else its chosen preset/emoji/face.
 * The ring and dot carry the state either way; callers put the face label in their own row label.
 * Pen media resolution mounts only when a host-managed `avatarImageUrl` is actually configured so
 * default SVG/preset faces never subscribe to session connection hooks.
 */
export function GoatBotFaceAvatar(props: GoatBotFaceAvatarProps) {
  const directExplicit = typeof props.imageUri === "string" && props.imageUri.trim() !== "" ? props.imageUri : null;
  if (directExplicit !== null) {
    return <GoatBotFaceAvatarInner {...props} imageUri={directExplicit} />;
  }
  const directFromUrl = directMobileBotAvatarUri(props.avatarImageUrl);
  if (directFromUrl !== null) {
    return <GoatBotFaceAvatarInner {...props} imageUri={directFromUrl} />;
  }
  const safePath = sanitizeBotAvatarPath(props.avatarImageUrl);
  if (safePath !== null && props.avatarEnvironmentId) {
    return (
      <Suspense fallback={<GoatBotFaceAvatarInner {...props} imageUri={null} />}>
        <LazyMobileBotAvatarImageBridge
          environmentId={props.avatarEnvironmentId}
          avatarImageUrl={safePath}
          sessionThreadId={props.avatarSessionThreadId}
          render={(resolvedUri) => <GoatBotFaceAvatarInner {...props} imageUri={resolvedUri} />}
        />
      </Suspense>
    );
  }
  return <GoatBotFaceAvatarInner {...props} imageUri={null} />;
}

function GoatBotFaceAvatarInner(props: {
  readonly state: GoatBotFaceState;
  readonly size: number;
  readonly motion?: FaceMotion | null;
  readonly emoji?: string | null | undefined;
  readonly imageUri?: string | null | undefined;
  readonly imageCrop?: string | null | undefined;
  readonly accent?: GoatBotAccent | null | undefined;
  readonly surface?: GoatBotAvatarSurface;
  readonly hideWaitingDot?: boolean;
}) {
  const [failedUri, setFailedUri] = useState<string | null>(null);
  const validImageUri =
    typeof props.imageUri === "string" && props.imageUri.trim() !== "" && failedUri !== props.imageUri
      ? props.imageUri
      : null;
  const picture = goatBotPicture(props.emoji);
  const shape = mobileBotShape(props.emoji);
  const signal = goatBotAvatarSignal(props.state, validImageUri !== null || picture !== null);
  const surface = useResolveClassNames("bg-grouped-card").backgroundColor;
  const awake = validImageUri === null && picture !== null ? (props.accent ?? null) : null;
  // Asleep, a coloured circle moves toward the surface instead of dimming its initial, whose colour
  // is chosen again for the mix; an uncoloured one dims as before.
  const accent =
    awake && signal.dimmed && typeof surface === "string"
      ? goatBotSleepingAccent(awake, surface)
      : awake;
  const place = props.surface ?? "screen";
  // A ring on a member's colour is parted from the fill by a hairline of the surface behind it, so
  // it reads on every colour; the circle keeps its size.
  const inset = accent !== null && signal.ring !== null;
  const borderRadius = validImageUri !== null ? avatarCropRadius(props.imageCrop, props.size) : props.size / 2;
  // Zero medallion backing behind drawn bot faces (docs/MOTION.md §1.1); keep circles only for image/emoji/initial avatars.
  const isDrawnFace = validImageUri === null && picture === null;
  const containerFillClass = inset
    ? SURFACE_FILL[place]
    : isDrawnFace
      ? "bg-transparent"
      : "bg-grouped-card";
  return (
    <View
      style={{
        width: props.size,
        height: props.size,
        borderRadius,
        ...(accent && !inset ? { backgroundColor: accent.background } : {}),
      }}
      className={`items-center justify-center rounded-full border ${containerFillClass} ${signal.ring === null ? "border-transparent" : RING[signal.ring]}`}
    >
      {inset && accent ? (
        <View
          className="absolute rounded-full"
          style={{ top: 1, right: 1, bottom: 1, left: 1, backgroundColor: accent.background }}
        />
      ) : null}
      {validImageUri !== null ? (
        <Image
          source={{ uri: validImageUri }}
          resizeMode="cover"
          onError={() => setFailedUri(validImageUri)}
          style={{
            width: props.size - 2,
            height: props.size - 2,
            borderRadius: Math.max(2, borderRadius - 1),
          }}
        />
      ) : shape !== null ? (
        <MobileBotFacePreset
          shape={shape}
          color={props.accent?.background}
          size={props.size}
          state={props.state}
          motion={props.motion ?? null}
        />
      ) : picture !== null ? (
        <Text
          allowFontScaling={false}
          // A picture longer than one glyph shrinks to fit; iOS shrinks it further if a glyph is wide.
          numberOfLines={1}
          adjustsFontSizeToFit
          style={{
            fontSize: goatBotPictureFontSize(picture, props.size),
            lineHeight: goatBotPictureFontSize(picture, props.size) * 1.24,
            ...(accent ? { color: accent.foreground } : {}),
          }}
          // A member's initial needs a text colour; an emoji ignores it.
          className={signal.dimmed && !accent ? "text-foreground opacity-50" : "text-foreground"}
        >
          {picture}
        </Text>
      ) : (
        <GoatBotFace
          state={props.state}
          size={signal.ring !== null ? props.size * 0.86 : props.size}
          outerSize={props.size}
          motion={props.motion ?? null}
        />
      )}
      {signal.waitingDot && !props.hideWaitingDot ? (
        <View
          className={`absolute rounded-full bg-warning-foreground ${DOT_RING[place]}`}
          style={waitingDotStyle(props.size)}
        />
      ) : null}
    </View>
  );
}

/** The progress line's face takes the screen's one motion from the header while the line shows. */
const PROGRESS_FACE_RANK = FACE_MOTION_RANK.header + 1;

/**
 * The bot beside what it is doing: its drawn face, moving only while the line is in view and motion
 * is allowed, or its emoji or initial on its avatar circle, which never moves.
 */
export function GoatBotProgressFace(props: {
  readonly state: GoatBotFaceState;
  readonly emoji?: string | null | undefined;
  readonly accent?: GoatBotAccent | null | undefined;
  readonly inView: boolean;
}) {
  const emoji = goatBotPicture(props.emoji);
  const shape = mobileBotShape(props.emoji);
  const accent = props.accent ?? null;
  const motion = useMobileGoatBotFaceMotion(
    props.state,
    PROGRESS_FACE_RANK,
    null,
    props.inView && (emoji === null || shape !== null),
  );
  return (
    <View
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      className="h-6 w-6 items-center justify-center"
    >
      {shape !== null ? (
        <MobileBotFacePreset shape={shape} color={accent?.background} size={20} state={props.state} motion={motion} />
      ) : emoji !== null ? (
        <View
          className="h-5 w-5 items-center justify-center rounded-full bg-grouped-card"
          style={accent ? { backgroundColor: accent.background } : undefined}
        >
          <Text
            allowFontScaling={false}
            className="text-foreground"
            numberOfLines={1}
            style={{
              fontSize: Math.min(11, goatBotPictureFontSize(emoji, 20)),
              lineHeight: 14,
              ...(accent ? { color: accent.foreground } : {}),
            }}
          >
            {emoji}
          </Text>
        </View>
      ) : (
        <GoatBotFace state={props.state} size={20} motion={motion} />
      )}
    </View>
  );
}

function GoatBotHeaderTitle(props: {
  readonly state: GoatBotFaceState;
  readonly motion: FaceMotion | null;
  readonly title: string;
  readonly emoji: string | null;
  readonly imageUri?: string | null | undefined;
  readonly avatarImageUrl?: string | null | undefined;
  readonly avatarEnvironmentId?: EnvironmentId | null | undefined;
  readonly avatarSessionThreadId?: string | null | undefined;
  readonly imageCrop?: string | null | undefined;
  readonly accent: GoatBotAccent | null;
  readonly onPress?: (() => void) | undefined;
  readonly onNewChat?: (() => void) | undefined;
  readonly newChatDisabled?: boolean | undefined;
  readonly newChatLabel?: string | undefined;
  readonly maxWidth?: number | undefined;
}) {
  const label = goatBotFaceLabel(props.state);
  const accessibilityLabel = label ? `${props.title}, ${label}` : props.title;
  if (props.onPress) {
    // The chat's header is one line: the bot's face/name pill (opens Home) plus compact `+` New chat beside it.
    return (
      <View
        collapsable={false}
        className="flex-row items-center gap-0.5"
        style={props.maxWidth !== undefined ? { maxWidth: props.maxWidth } : undefined}
      >
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={accessibilityLabel}
          accessibilityHint={`Opens ${props.title}'s home`}
          onPress={props.onPress}
          className="min-h-[44px] min-w-0 shrink justify-center"
        >
          <View
            collapsable={false}
            className="min-w-0 flex-row items-center gap-2 rounded-full bg-goat-bot-message py-1 pl-1 pr-3"
          >
            <View
              className="shrink-0"
              accessibilityElementsHidden
              importantForAccessibility="no-hide-descendants"
            >
              <GoatBotFaceAvatar
                state={props.state}
                size={28}
                motion={props.motion}
                emoji={props.emoji}
                imageUri={props.imageUri}
                avatarImageUrl={props.avatarImageUrl}
                avatarEnvironmentId={props.avatarEnvironmentId}
                avatarSessionThreadId={props.avatarSessionThreadId}
                imageCrop={props.imageCrop}
                accent={props.accent}
                surface="chip"
              />
            </View>
            <Text
              key={accessibilityLabel}
              numberOfLines={1}
              maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE}
              className="min-w-0 shrink text-base font-semibold text-foreground"
            >
              {props.title}
            </Text>
            <View className="shrink-0">
              <SymbolView name="chevron.down" size={11} tintColorClassName="accent-icon-muted" />
            </View>
          </View>
        </Pressable>
        {props.onNewChat ? (
          <Pressable
            testID="goat-bot-chat-new"
            accessibilityRole="button"
            accessibilityLabel={props.newChatLabel ?? "New chat"}
            disabled={props.newChatDisabled}
            onPress={props.onNewChat}
            className="min-h-[44px] min-w-[44px] shrink-0 items-center justify-center active:opacity-70"
            style={{ opacity: props.newChatDisabled ? 0.5 : 1 }}
          >
            <View className="h-9 w-9 items-center justify-center rounded-full bg-goat-bot-message">
              <SymbolView name="plus" size={15} tintColorClassName="accent-icon" />
            </View>
          </Pressable>
        ) : null}
      </View>
    );
  }
  return (
    // Unflattened so the text swap below stays in this row and leaves the native title view alone.
    <View collapsable={false} className="flex-row items-center gap-2">
      <View accessibilityElementsHidden importantForAccessibility="no-hide-descendants">
        <GoatBotFaceAvatar
          state={props.state}
          size={28}
          motion={props.motion}
          emoji={props.emoji}
          imageUri={props.imageUri}
          avatarImageUrl={props.avatarImageUrl}
          avatarEnvironmentId={props.avatarEnvironmentId}
          avatarSessionThreadId={props.avatarSessionThreadId}
          imageCrop={props.imageCrop}
          accent={props.accent}
        />
      </View>
      {/* VoiceOver reads the text element here, and iOS keeps a text's first label until its text
          changes; a new key gives each state a fresh element instead of a stale second one. */}
      <Text
        key={accessibilityLabel}
        accessibilityRole="header"
        accessibilityLabel={accessibilityLabel}
        className="text-base font-semibold text-foreground"
      >
        {props.title}
      </Text>
    </View>
  );
}

/** The bot's face as it is now, for the chat's header chip on Android, which draws its own. */
export function GoatBotChipFace(props: {
  readonly activity: GoatBotFaceInput["activity"];
  /** A member bot's conversation; the main bot's when absent. */
  readonly conversation?: Parameters<typeof useMobileGoatBotFace>[1];
  /** The bot's profile avatar, or a member's initial. */
  readonly emoji?: string | null | undefined;
  readonly imageUri?: string | null | undefined;
  readonly avatarImageUrl?: string | null | undefined;
  readonly avatarEnvironmentId?: EnvironmentId | null | undefined;
  readonly avatarSessionThreadId?: string | null | undefined;
  readonly imageCrop?: string | null | undefined;
  readonly accent?: GoatBotAccent | null | undefined;
}) {
  const face = useMobileGoatBotFace(props.activity, props.conversation);
  return (
    <GoatBotFaceAvatar
      state={face.state}
      size={24}
      emoji={props.emoji}
      imageUri={props.imageUri}
      avatarImageUrl={props.avatarImageUrl}
      avatarEnvironmentId={props.avatarEnvironmentId}
      avatarSessionThreadId={props.avatarSessionThreadId}
      imageCrop={props.imageCrop}
      accent={props.accent}
      surface="chip"
    />
  );
}

/** Puts the main bot's face in the native header title (iOS; Android hides this header). */
export function GoatBotHeaderFace(props: {
  readonly activity: GoatBotFaceInput["activity"];
  readonly title: string;
  /** A member bot's conversation; the main bot's when absent. */
  readonly conversation?: Parameters<typeof useMobileGoatBotFace>[1];
  /** The bot's profile avatar. */
  readonly emoji?: string | null | undefined;
  readonly imageUri?: string | null | undefined;
  readonly avatarImageUrl?: string | null | undefined;
  readonly avatarEnvironmentId?: EnvironmentId | null | undefined;
  readonly avatarSessionThreadId?: string | null | undefined;
  readonly imageCrop?: string | null | undefined;
  readonly accent?: GoatBotAccent | null | undefined;
  /** Opens the bot's home; absent on a task's own screen, whose header is that task. */
  readonly onPress?: (() => void) | undefined;
  /** Starts a new chat tab beside the bot name chip when the host supports bot chat tabs. */
  readonly onNewChat?: (() => void) | undefined;
  readonly newChatDisabled?: boolean | undefined;
  /** Number of trailing iOS header buttons (Reopen + Find) so the center slot never collides on narrow iPhones. */
  readonly trailingItemCount?: number | undefined;
}) {
  const gt = useSafeGT();
  const { width: windowWidth } = useWindowDimensions();
  const trailingCount = props.trailingItemCount ?? 1;
  // Reserve symmetrical leading/trailing clearance in UIKit's titleItem (44pt + margins per side, wider when 2 trailing glass items show).
  const titleMaxWidth = Math.max(120, Math.floor(windowWidth - (trailingCount >= 2 ? 204 : 144)));
  const face = useMobileGoatBotFace(props.activity, props.conversation);
  const shape = mobileBotShape(props.emoji);
  const picture = goatBotPicture(props.emoji);
  const emoji = shape ?? picture;
  const hasImage =
    (typeof props.imageUri === "string" && props.imageUri.trim() !== "") ||
    hasMobileBotAvatarImage(props.avatarImageUrl);
  // The header shows whenever its screen is focused, which the motion hook already checks; an
  // emoji or custom image has no animated eyes, so it never takes the moving face slot.
  const motion = useMobileGoatBotFaceMotion(
    face.state,
    FACE_MOTION_RANK.header,
    face.since,
    !hasImage && (shape !== null || picture === null),
  );
  const { state } = face;
  const title = props.title;
  const onPress = props.onPress;
  const onNewChat = props.onNewChat;
  const newChatDisabled = Boolean(props.newChatDisabled);
  const newChatLabel = gt("New chat");
  const accent = props.accent ?? null;
  const imageUri = props.imageUri ?? null;
  const avatarImageUrl = props.avatarImageUrl ?? null;
  const avatarEnvironmentId = props.avatarEnvironmentId ?? null;
  const avatarSessionThreadId = props.avatarSessionThreadId ?? null;
  const imageCrop = props.imageCrop ?? null;
  const renderTitle = useCallback(
    () => (
      <GoatBotHeaderTitle
        state={state}
        motion={motion}
        title={title}
        emoji={emoji}
        imageUri={imageUri}
        avatarImageUrl={avatarImageUrl}
        avatarEnvironmentId={avatarEnvironmentId}
        avatarSessionThreadId={avatarSessionThreadId}
        imageCrop={imageCrop}
        accent={accent}
        onPress={onPress}
        onNewChat={onNewChat}
        newChatDisabled={newChatDisabled}
        newChatLabel={newChatLabel}
        maxWidth={titleMaxWidth}
      />
    ),
    [state, motion, title, emoji, imageUri, avatarImageUrl, avatarEnvironmentId, avatarSessionThreadId, imageCrop, accent, onPress, onNewChat, newChatDisabled, newChatLabel, titleMaxWidth],
  );
  return (
    <NativeStackScreenOptions
      // The title is also the navigation bar's accessible name; the stack's default says GOAT Bot.
      options={{ title, headerTitle: renderTitle }}
      optionsVersion={`${title}:${state}:${emoji ?? ""}:${imageUri ?? ""}:${avatarEnvironmentId ?? ""}:${avatarSessionThreadId ?? ""}:${avatarImageUrl ?? ""}:${imageCrop ?? ""}:${accent?.background ?? ""}:${motion === null ? "still" : "moving"}:${onPress ? "chip" : "title"}:${onNewChat ? "new" : "none"}:${newChatDisabled ? "busy" : "idle"}:${newChatLabel}:${titleMaxWidth}`}
    />
  );
}
