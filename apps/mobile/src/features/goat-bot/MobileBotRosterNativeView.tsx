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
import { lazy, Suspense, useEffect, useMemo, useState, type ReactNode } from "react";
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
  return useMemo(() => {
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
  }, [screen, groupedCard, foreground, foregroundMuted, border, rowHover, attention, statusOnline,
    icon, iconMuted, active, failed, finished]);
}

/** Reports one host photo's local URI once the lazy Pen bridge resolves it. */
function PhotoReport(props: {
  readonly request: PhotoRequest;
  readonly uri: string | null;
  readonly onUri: (request: PhotoRequest, uri: string | null) => void;
}) {
  const { request, uri, onUri } = props;
  // oxlint-disable-next-line goat/react-effect-budget -- a photo resolves after the first frame; one roster update per photo, as each RN avatar re-rendered
  useEffect(() => {
    if (request.uri !== uri) onUri(request, uri);
  }, [request, uri, onUri]);
  return null;
}

export interface MobileBotRosterNativeProps {
  /** Opaque, in-memory authority for this roster. Never sent to native. */
  readonly rosterSession: object;
  readonly rosterWidth?: number | undefined;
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

// The screen projects fresh row and profile objects even for unrelated parent updates.
function sameRow(a: MobileBotRosterNativeRow, b: MobileBotRosterNativeRow | undefined): boolean {
  if (!b) return false;
  const x = a.profile;
  const y = b.profile;
  return a === b || (
    a.id === b.id && a.section === b.section && a.name === b.name && a.subtitle === b.subtitle &&
    a.showSubtitle === b.showSubtitle && a.status === b.status && a.label === b.label &&
    a.needsYouDot === b.needsYouDot && a.faceState === b.faceState &&
    a.pin?.label === b.pin?.label && a.pin?.enabled === b.pin?.enabled &&
    a.unpin?.label === b.unpin?.label && a.unpin?.text === b.unpin?.text &&
    x?.name === y?.name && x?.role === y?.role && x?.avatar === y?.avatar && x?.color === y?.color &&
    x?.avatarCrop === y?.avatarCrop && x?.avatarImageUrl === y?.avatarImageUrl &&
    x?.environmentId === y?.environmentId && x?.sessionThreadId === y?.sessionThreadId
  );
}

interface PhotoRequest {
  readonly id: number;
  readonly key: string;
  readonly environmentId: EnvironmentId;
  readonly avatarImageUrl: string;
  readonly sessionThreadId?: string | null | undefined;
  readonly uri: string | null;
}

type RowInputs = Pick<MobileBotRosterNativeProps, "rows" | "environmentId" | "rosterSession">;

interface Projection extends RowInputs {
  readonly nextId: number;
  readonly keys: ReadonlyArray<string | null>;
  readonly photos: ReadonlyMap<string, PhotoRequest>;
}

// Reconcile before commit. Only continuously visible requests in the same session keep their
// bridge and URI. A returning path gets a fresh mount even when the owner and thread match.
function projectRows({ rows, environmentId, rosterSession }: RowInputs, previous?: Projection): Projection {
  const sameSession = previous !== undefined && previous.rosterSession === rosterSession &&
    previous.environmentId === environmentId;
  if (sameSession && rows.length === previous.rows.length) {
    if (rows === previous.rows || rows.every((row, i) => sameRow(row, previous.rows[i]))) return previous;
  }

  let nextId = previous?.nextId ?? 0;
  const photos = new Map<string, PhotoRequest>();
  const keys = rows.map(({ profile }) => {
    const owner = profile?.environmentId ?? environmentId;
    const path = sanitizeBotAvatarPath(profile?.avatarImageUrl);
    if (!environmentId || !owner || !path) return null;
    const sessionThreadId = profile?.sessionThreadId;
    const key = JSON.stringify([owner, path, sessionThreadId ?? null]);
    if (!photos.has(key)) {
      const prior = sameSession ? previous.photos.get(key) : undefined;
      photos.set(key, prior ?? {
        id: nextId++, key, environmentId: owner, avatarImageUrl: path, sessionThreadId, uri: null,
      });
    }
    return key;
  });
  return { rows, environmentId, rosterSession, nextId, keys, photos };
}

/**
 * The Bots tab's pinned grid and bot rows as one native view (modules/goat-bot-roster). The caller decides
 * rows, order, labels and taps; this builds the avatars and theme and hands the model over.
 */
export function MobileBotRosterNative(props: MobileBotRosterNativeProps) {
  const theme = useRosterAvatarTheme();
  const [refused, setRefused] = useState<string | null>(null);
  if (theme === null || refused !== null) return props.fallback;
  return <NativeRosterContent {...props} theme={theme} onRefused={setRefused} />;
}

function NativeRosterContent(props: MobileBotRosterNativeProps & {
  readonly theme: RosterAvatarTheme;
  readonly onRefused: (reason: string) => void;
}) {
  const { theme, epoch, populated, source, listHeader, rosterWidth } = props;
  const { width, fontScale } = useWindowDimensions();
  const [previous, setProjection] = useState(() => projectRows(props));
  const current = projectRows(props, previous);
  if (current !== previous) setProjection(current);

  const sources = useMemo(() => {
    const onUri = (request: PhotoRequest, uri: string | null) => setProjection((state) => {
      const active = state.photos.get(request.key);
      if (active?.id !== request.id || active.uri === uri) return state;
      return { ...state, photos: new Map(state.photos).set(request.key, { ...active, uri }) };
    });
    return Array.from(current.photos.values(), (request) => (
      <Suspense key={request.id} fallback={null}>
        <LazyMobileBotAvatarImageBridge
          environmentId={request.environmentId}
          avatarImageUrl={request.avatarImageUrl}
          sessionThreadId={request.sessionThreadId}
          render={(uri) => <PhotoReport request={request} uri={uri} onUri={onUri} />}
        />
      </Suspense>
    ));
  }, [current.photos]);
  const rows = useMemo(() => current.rows.map(({ profile, faceState, ...row }, i): RosterRow => {
    const key = current.keys[i];
    const photoUri = key ? current.photos.get(key)?.uri ?? null : directMobileBotAvatarUri(profile?.avatarImageUrl);
    return {
      ...row,
      avatar: mobileBotRosterAvatar({
        profile, state: faceState, size: row.section === "pinned" ? PINNED_FACE : ROW_FACE, photoUri, theme,
      }),
    };
  }), [current, theme]);
  const moreLabel = props.more?.label;
  const model = useMemo<RosterModel>(() => ({
    epoch, populated, source, fontScale, theme: theme.roster, pinIcon: ICON_PATHS.pin, listHeader,
    more: moreLabel === undefined ? null : { label: moreLabel }, rows,
  }), [epoch, populated, source, fontScale, theme.roster, listHeader, moreLabel, rows]);
  const availableWidth = rosterWidth !== undefined && rosterWidth > 0 ? rosterWidth : width;
  const estimatedHeight = useMemo(() => estimateRosterHeight(model, availableWidth), [model, availableWidth]);
  return (
    <>
      <GoatBotRosterView
        model={model}
        estimatedHeight={estimatedHeight}
        onAction={props.onAction}
        onFirstPopulatedDisplay={props.onFirstPopulatedDisplay}
        onUnsupported={(event) => {
          console.warn(`[bot-roster] native roster refused its model (${event.reason}); drawing the React Native list`);
          props.onRefused(event.reason);
        }}
      />
      {sources}
    </>
  );
}
