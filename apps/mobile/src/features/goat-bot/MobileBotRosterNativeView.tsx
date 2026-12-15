import { COLORS } from "@goat2/bot-face/shapes";
import { SHAPES, normalizeBotAvatarCrop, sanitizeBotAvatarPath } from "@goat2/bot-face/shapes";
import {
  GOAT_BOT_HEAD_PATH,
  GOAT_BOT_HEAD_SLEEP_MARK_PATH,
  GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH,
  GOAT_BOT_HEAD_STROKE_WIDTH,
  GOAT_BOT_HEAD_VIEWBOX,
  goatBotAccent,
  goatBotAvatarSignal,
  goatBotHeadArt,
  type GoatBotAccent,
  type GoatBotFaceState,
} from "@goat2/client-runtime/goatBot";
import type { BotProfile, EnvironmentId } from "@goat2/contracts";
import { lazy, Suspense, useEffect, useState, type ReactNode } from "react";
import { useWindowDimensions } from "react-native";
import { useResolveClassNames } from "uniwind";

import {
  estimateRosterHeight,
  GoatBotRosterView,
  type RosterActionEvent,
  type RosterArt,
  type RosterAvatar,
  type RosterFirstPopulatedEvent,
  type RosterFrame,
  type RosterModel,
  type RosterPath,
  type RosterRow,
  type RosterTheme,
} from "../../../modules/goat-bot-roster/index.ts";
import { themeColorToNativeColor } from "../../lib/mobileTheme";
import { goatBotPicture, goatBotPictureFontSize } from "./goatBotAvatarPicture";
import { goatBotSleepingAccent } from "./goatBotSleepingAccent";
import { directMobileBotAvatarUri } from "./mobileBotAvatarPath";
import { memberStateEyes, mobileBotShape } from "./MobileBotFacePreset";
import { ICON_PATHS } from "./MobileBotSvgChips";
import { mobileGoatBotMemberPicture } from "./mobileGoatBotMembers";

// Same lazy bridge GoatBotFaceAvatar uses: the Pen tunnel stays out of the startup graph and a photo is
// fetched through the same cache and in-flight dedup, so the native list adds no request.
const LazyMobileBotAvatarImageBridge = lazy(async () => ({
  default: (await import("./MobileBotAvatarImageBridge")).MobileBotAvatarImageBridge,
}));

type DisplayProfile = Pick<BotProfile, "name" | "role" | "avatar" | "color" | "avatarImageUrl" | "avatarCrop"> &
  Partial<Pick<BotProfile, "environmentId" | "sessionThreadId">>;

/** One bot as the Bots tab lists it; the native list draws its avatar from the profile. */
export interface MobileBotRosterNativeRow
  extends Omit<RosterRow, "avatar"> {
  readonly profile: DisplayProfile | null;
  readonly faceState: GoatBotFaceState;
}

/** Colours of the avatar and roster, resolved from the active theme as the React Native list draws them. */
export interface RosterAvatarTheme {
  readonly roster: RosterTheme;
  readonly ink: string;
  readonly eyes: string;
  readonly rings: Readonly<Record<"active" | "failed" | "finished", string>>;
}

const PINNED_FACE = 66;
const ROW_FACE = 34;
/** The GOAT head spans this share of its circle (GoatBotFaceAvatarInner). */
const HEAD_SCALE = 0.86;
const VIEWBOX: readonly [number, number, number, number] = (() => {
  const [x = 0, y = 0, w = 20, h = 20] = GOAT_BOT_HEAD_VIEWBOX.split(/\s+/u).map(Number);
  return [x, y, w, h];
})();

/** GoatBotFace.tsx avatarCropRadius: a photo's corner for its crop. */
function cropRadius(crop: string | null | undefined, size: number): number {
  const normalized = normalizeBotAvatarCrop(crop);
  if (normalized === "square") return Math.max(2, Math.round(size * 0.08));
  if (normalized === "rounded") return Math.max(4, Math.round(size * 0.24));
  return size / 2;
}

function headArt(state: GoatBotFaceState, theme: RosterAvatarTheme): RosterArt {
  const art = goatBotHeadArt(state);
  const paths: RosterPath[] = [{ d: GOAT_BOT_HEAD_PATH, fill: theme.ink }];
  if (art.sleepMark)
    paths.push({ d: GOAT_BOT_HEAD_SLEEP_MARK_PATH, stroke: theme.ink, strokeWidth: GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH, round: true });
  if (art.eyes !== "") paths.push({ d: art.eyes, fill: theme.eyes });
  if (art.strokes !== "")
    paths.push({ d: art.strokes, stroke: theme.eyes, strokeWidth: GOAT_BOT_HEAD_STROKE_WIDTH, round: true });
  if (art.accent) paths.push({ d: art.accent, stroke: theme.eyes, strokeWidth: 1.05, round: true });
  return { viewBox: VIEWBOX, scale: HEAD_SCALE, paths };
}

function presetArt(
  shape: NonNullable<ReturnType<typeof mobileBotShape>>,
  color: string | undefined,
  state: GoatBotFaceState,
  theme: RosterAvatarTheme,
): RosterArt {
  const eyes = memberStateEyes(shape, state);
  const fill = color ?? COLORS.zinc.hex;
  const paths: RosterPath[] = [{ d: SHAPES[shape].body, fill }];
  if (eyes.sleepMark)
    paths.push({
      d: GOAT_BOT_HEAD_SLEEP_MARK_PATH,
      stroke: fill,
      strokeWidth: GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH,
      round: true,
      transform: [2, 0, 0, 2, -4, 0],
    });
  if (eyes.eyes) paths.push({ d: eyes.eyes, fill: theme.eyes });
  if (eyes.strokes)
    paths.push({ d: eyes.strokes, stroke: theme.eyes, strokeWidth: GOAT_BOT_HEAD_STROKE_WIDTH * 1.9, round: true });
  if (eyes.accent) paths.push({ d: eyes.accent, stroke: theme.eyes, strokeWidth: 1.8, round: true });
  return { viewBox: [0, 0, 40, 40], scale: 1, paths };
}

/**
 * The avatar GoatBotFaceAvatar draws for this profile, state and size (GoatBotFace.tsx GoatBotFaceAvatarInner,
 * with MobileBotProfileAvatar's emoji and accent): `frame`/`content` without a photo, `photo` with its own
 * frame when a local photo is known. Exported for its tests.
 */
export function mobileBotRosterAvatar(input: {
  readonly profile: DisplayProfile | null;
  readonly state: GoatBotFaceState;
  readonly size: number;
  readonly photoUri: string | null;
  readonly theme: RosterAvatarTheme;
}): RosterAvatar {
  const { profile: bot, state, size, theme } = input;
  const emoji = bot?.avatar ?? (bot?.role === "member" ? mobileGoatBotMemberPicture(bot) : null);
  const accent = goatBotAccent(bot);
  const frameFor = (imageUri: string | null): { frame: RosterFrame; picture: string | null; dimmed: boolean; tint: GoatBotAccent | null } => {
    const picture = goatBotPicture(emoji);
    const signal = goatBotAvatarSignal(state, imageUri !== null || picture !== null);
    const awake = imageUri === null && picture !== null ? accent : null;
    const tint = awake && signal.dimmed ? goatBotSleepingAccent(awake, theme.roster.groupedCard) : awake;
    const inset = tint !== null && signal.ring !== null;
    return {
      frame: {
        radius: imageUri !== null ? cropRadius(bot?.avatarCrop, size) : size / 2,
        fill: inset ? theme.roster.screen : (tint?.background ?? theme.roster.groupedCard),
        inset: inset && tint ? tint.background : null,
        ring: signal.ring === null ? null : theme.rings[signal.ring],
      },
      picture,
      dimmed: signal.dimmed,
      tint,
    };
  };
  const plain = frameFor(null);
  const shape = mobileBotShape(emoji);
  const content: RosterAvatar["content"] =
    shape !== null
      ? { kind: "art", art: presetArt(shape, accent?.background, state, theme) }
      : plain.picture !== null
        ? {
            kind: "picture",
            text: plain.picture,
            fontSize: goatBotPictureFontSize(plain.picture, size),
            color: plain.tint?.foreground ?? theme.roster.foreground,
            opacity: plain.dimmed && !plain.tint ? 0.5 : 1,
          }
        : { kind: "art", art: headArt(state, theme) };
  return {
    size,
    frame: plain.frame,
    content,
    photo: input.photoUri === null ? null : { uri: input.photoUri, frame: frameFor(input.photoUri).frame },
  };
}

function nativeColor(value: unknown): string | null {
  return typeof value === "string" && value.trim() !== "" ? themeColorToNativeColor(value) : null;
}

/** The roster's colours from the active theme; null when one cannot be read (the React Native list then draws). */
function useRosterAvatarTheme(): RosterAvatarTheme | null {
  const screen = nativeColor(useResolveClassNames("bg-screen").backgroundColor);
  const groupedCard = nativeColor(useResolveClassNames("bg-grouped-card").backgroundColor);
  const foreground = nativeColor(useResolveClassNames("text-foreground").color);
  const foregroundMuted = nativeColor(useResolveClassNames("text-foreground-muted").color);
  const border = nativeColor(useResolveClassNames("border-border").borderColor);
  const rowHover = nativeColor(useResolveClassNames("bg-row-hover").backgroundColor);
  const attention = nativeColor(useResolveClassNames("bg-attention").backgroundColor);
  const statusOnline = nativeColor(useResolveClassNames("bg-status-online").backgroundColor);
  const icon = nativeColor(useResolveClassNames("text-icon").color);
  const iconMuted = nativeColor(useResolveClassNames("text-icon-muted").color);
  const active = nativeColor(useResolveClassNames("border-primary").borderColor);
  const failed = nativeColor(useResolveClassNames("border-danger-foreground").borderColor);
  const finished = nativeColor(useResolveClassNames("border-adaptive-emerald-600-400").borderColor);
  if (
    screen === null || groupedCard === null || foreground === null || foregroundMuted === null || border === null ||
    rowHover === null || attention === null || statusOnline === null || icon === null || iconMuted === null ||
    active === null || failed === null || finished === null
  )
    return null;
  return {
    roster: { screen, groupedCard, foreground, foregroundMuted, border, rowHover, attention, statusOnline, icon, iconMuted },
    ink: icon,
    eyes: screen,
    rings: { active, failed, finished },
  };
}

/** Reports one host photo's local URI once the lazy Pen bridge resolves it. */
function PhotoReport(props: {
  readonly photoKey: string;
  readonly uri: string | null;
  readonly onUri: (key: string, uri: string | null) => void;
}) {
  const { photoKey, uri, onUri } = props;
  // oxlint-disable-next-line goat/react-effect-budget -- a photo resolves after the first frame; one roster update per photo, as each RN avatar re-rendered
  useEffect(() => {
    onUri(photoKey, uri);
  }, [photoKey, uri, onUri]);
  return null;
}

function photoKeyOf(environmentId: EnvironmentId, path: string, sessionThreadId: string | null | undefined) {
  return JSON.stringify([environmentId, path, sessionThreadId ?? null]);
}

export interface MobileBotRosterNativeProps {
  readonly environmentId: EnvironmentId | null;
  readonly rows: ReadonlyArray<MobileBotRosterNativeRow>;
  readonly epoch: string;
  readonly populated: boolean;
  readonly source: RosterModel["source"];
  readonly listHeader: string | null;
  readonly more: RosterModel["more"];
  readonly onAction: (action: RosterActionEvent) => void;
  readonly onFirstPopulatedDisplay?: (event: RosterFirstPopulatedEvent) => void;
  /** The React Native list, drawn when the theme cannot be read or the native view refuses the model. */
  readonly fallback: ReactNode;
}

/**
 * The Bots tab's pinned grid and bot rows as one native view (modules/goat-bot-roster). The caller decides
 * rows, order, labels and taps; this builds the avatars and theme and hands the model over.
 */
export function MobileBotRosterNative(props: MobileBotRosterNativeProps) {
  const theme = useRosterAvatarTheme();
  const { width, fontScale } = useWindowDimensions();
  const [photos, setPhotos] = useState<ReadonlyMap<string, string | null>>(() => new Map());
  const [refused, setRefused] = useState<string | null>(null);
  const onUri = (key: string, uri: string | null) =>
    setPhotos((previous) => (previous.get(key) === uri ? previous : new Map(previous).set(key, uri)));
  if (theme === null || refused !== null) return props.fallback;

  const sources: ReactNode[] = [];
  const rows: RosterRow[] = props.rows.map(({ profile, faceState, ...row }) => {
    const owner = profile?.environmentId ?? props.environmentId;
    const direct = directMobileBotAvatarUri(profile?.avatarImageUrl);
    const path = direct === null ? sanitizeBotAvatarPath(profile?.avatarImageUrl) : null;
    let photoUri = direct;
    if (path !== null && owner) {
      const key = photoKeyOf(owner, path, profile?.sessionThreadId);
      photoUri = photos.get(key) ?? null;
      sources.push(
        <Suspense key={key} fallback={null}>
          <LazyMobileBotAvatarImageBridge
            environmentId={owner}
            avatarImageUrl={path}
            sessionThreadId={profile?.sessionThreadId}
            render={(uri) => <PhotoReport photoKey={key} uri={uri} onUri={onUri} />}
          />
        </Suspense>,
      );
    }
    return {
      ...row,
      avatar: mobileBotRosterAvatar({
        profile,
        state: faceState,
        size: row.section === "pinned" ? PINNED_FACE : ROW_FACE,
        photoUri,
        theme,
      }),
    };
  });
  const model: RosterModel = {
    epoch: props.epoch,
    populated: props.populated,
    source: props.source,
    fontScale,
    theme: theme.roster,
    pinIcon: ICON_PATHS.pin,
    listHeader: props.listHeader,
    more: props.more,
    rows,
  };
  return (
    <>
      <GoatBotRosterView
        model={model}
        estimatedHeight={estimateRosterHeight(model, width)}
        onAction={props.onAction}
        onFirstPopulatedDisplay={props.onFirstPopulatedDisplay}
        onUnsupported={(event) => {
          console.warn(`[bot-roster] native roster refused its model (${event.reason}); drawing the React Native list`);
          setRefused(event.reason);
        }}
      />
      {sources}
    </>
  );
}
