import {
  COLORS,
  SHAPES,
  normalizeBotAvatarCrop,
  resolveFaceColorHex,
  type BotAvatarCrop,
} from "@goat2/bot-face/shapes";
import {
  GOAT_BOT_HEAD_PATH,
  goatBotAccent,
  goatBotAvatarEmoji,
} from "@goat2/client-runtime/goatBot";

import type { MobileThemeVariables } from "./mobileTheme";

export interface ComposerBotMentionTarget {
  readonly botId: string;
  readonly handle: string;
  readonly name: string;
  readonly role: "main" | "member";
  readonly avatar: string | null;
  readonly color?: string | null | undefined;
  /** Resolved local (`file://` or `data:image/`) custom avatar URI when available. */
  readonly avatarImageUri?: string | null | undefined;
  readonly avatarCrop?: string | null | undefined;
}

export interface ComposerBotAvatarEllipse {
  readonly cx: number;
  readonly cy: number;
  readonly rx: number;
  readonly ry: number;
}

export interface ComposerBotAvatarEye {
  readonly cx: number;
  readonly cy: number;
  readonly rx: number;
  readonly ry: number;
  readonly rotateDeg: number;
}

export interface ComposerBotAvatarPayload {
  readonly kind: "vector" | "glyph" | "image";
  readonly crop?: BotAvatarCrop | undefined;
  readonly viewBox?: readonly [number, number, number, number] | undefined;
  readonly bodyPaths?: ReadonlyArray<string> | undefined;
  readonly bodyEllipses?: ReadonlyArray<ComposerBotAvatarEllipse> | undefined;
  readonly eyes?: ReadonlyArray<ComposerBotAvatarEye> | undefined;
  readonly bodyFill?: string | undefined;
  readonly eyesFill?: string | undefined;
  readonly glyph?: string | undefined;
  readonly badgeFill?: string | undefined;
  readonly badgeTextFill?: string | undefined;
}

export interface ResolvedComposerBotChip {
  readonly label: string;
  readonly iconUri: string | null;
  readonly botAvatar: ComposerBotAvatarPayload;
}

type ShapeKey = keyof typeof SHAPES;

const FACE_SHAPE_NAMES: ReadonlySet<string> = new Set([
  "goat",
  "circle",
  "square",
  ...Object.keys(SHAPES),
]);

/**
 * GOAT_BOT_HEAD_PATH's non-arc subpaths (ears and horns: strictly M/C/Z).
 * The head's base oval is emitted separately as `GOAT_HEAD_ELLIPSE` so native
 * Swift and Kotlin renderers draw exact geometry with zero SVG arc parsing.
 */
const GOAT_HEAD_EAR_HORN_PATHS: ReadonlyArray<string> = GOAT_BOT_HEAD_PATH.split(/(?=\bM)/)
  .map((part) => part.trim())
  .filter((part) => part.length > 0 && !/[aA]/.test(part));

const GOAT_HEAD_VIEWBOX: readonly [number, number, number, number] = [2, 2, 20, 20];
const GOAT_HEAD_ELLIPSE: ReadonlyArray<ComposerBotAvatarEllipse> = [
  { cx: 12, cy: 13, rx: 6.5, ry: 7.1 },
];
// Matches packages/goat2-client/src/shared/botFaceHead.ts idle eyes (LEFT=8.9, RIGHT=15.1, EYE_Y=12.4, HALF_WIDTH=0.9, HALF_HEIGHT=1.85, LEAN=6).
const GOAT_HEAD_EYES: ReadonlyArray<ComposerBotAvatarEye> = [
  { cx: 8.9, cy: 12.4, rx: 0.9, ry: 1.85, rotateDeg: 6 },
  { cx: 15.1, cy: 12.4, rx: 0.9, ry: 1.85, rotateDeg: -6 },
];

const MEMBER_SHAPE_VIEWBOX: readonly [number, number, number, number] = [0, 0, 40, 40];

function normalizeMentionKey(value: string): string {
  return value.normalize("NFC").trim().replace(/^@+/, "").toLowerCase();
}

function isDirectLocalAvatarUri(uri: string | null | undefined): uri is string {
  if (typeof uri !== "string") return false;
  const trimmed = uri.trim();
  return trimmed.startsWith("file://") || trimmed.startsWith("data:image/");
}

function shapeKeyOf(value: string | null | undefined): ShapeKey | null {
  return value && Object.hasOwn(SHAPES, value) ? (value as ShapeKey) : null;
}

function memberFallbackInitial(name: string): string | null {
  const trimmed = name.trim();
  if (trimmed.length === 0) return null;
  const [first] = Array.from(trimmed);
  return first ? first.toLocaleUpperCase() : null;
}

function resolveBotAccent(bot: ComposerBotMentionTarget) {
  const rawColor = bot.color?.trim();
  if (!rawColor) {
    return bot.role === "member" ? goatBotAccent({ role: "member", color: undefined }) : null;
  }
  const resolvedHex = resolveFaceColorHex(rawColor);
  return goatBotAccent({ role: "member", color: resolvedHex });
}

function buildFallbackFace(
  bot: ComposerBotMentionTarget,
  theme: MobileThemeVariables,
): Omit<ComposerBotAvatarPayload, "kind" | "crop"> & { readonly fallbackKind: "vector" | "glyph" } {
  const eyesFill = theme["--color-screen"];
  const shape = shapeKeyOf(bot.avatar);
  const accent = resolveBotAccent(bot);

  if (shape !== null) {
    const art = SHAPES[shape];
    const bodyFill = accent?.background ?? COLORS.zinc.hex;
    return {
      fallbackKind: "vector",
      viewBox: MEMBER_SHAPE_VIEWBOX,
      bodyPaths: [art.body],
      bodyEllipses: [],
      eyes: art.eyes.map((eye) => ({
        cx: Number(eye.x) + 1.6,
        cy: Number(eye.y) + 3.3,
        rx: 1.6,
        ry: 3.3,
        rotateDeg: 0,
      })),
      bodyFill,
      eyesFill,
    };
  }

  const rawPicture = goatBotAvatarEmoji(bot.avatar);
  const emoji = rawPicture !== null && !FACE_SHAPE_NAMES.has(rawPicture) ? rawPicture : null;
  const glyph = emoji ?? (bot.role === "member" ? memberFallbackInitial(bot.name) : null);
  if (glyph !== null) {
    return {
      fallbackKind: "glyph",
      glyph,
      badgeFill: accent?.background ?? theme["--color-grouped-card"],
      badgeTextFill: accent?.foreground ?? theme["--color-foreground"],
    };
  }

  return {
    fallbackKind: "vector",
    viewBox: GOAT_HEAD_VIEWBOX,
    bodyPaths: GOAT_HEAD_EAR_HORN_PATHS,
    bodyEllipses: GOAT_HEAD_ELLIPSE,
    eyes: GOAT_HEAD_EYES,
    bodyFill: theme["--color-icon"],
    eyesFill,
  };
}

/** Case- and NFC-normalized lookup table for active bot `@handle` mentions in the composer. */
export function buildComposerBotMentionIndex(
  bots: ReadonlyArray<ComposerBotMentionTarget> | undefined,
): ReadonlyMap<string, ComposerBotMentionTarget> | null {
  if (!bots || bots.length === 0) return null;
  const index = new Map<string, ComposerBotMentionTarget>();
  for (const bot of bots) {
    const handleKey = normalizeMentionKey(bot.handle);
    if (handleKey.length > 0 && !index.has(handleKey)) {
      index.set(handleKey, bot);
    }
    const nameKey = normalizeMentionKey(bot.name);
    if (nameKey.length > 0 && !index.has(nameKey)) {
      index.set(nameKey, bot);
    }
  }
  return index.size > 0 ? index : null;
}

/**
 * Resolves a composer `@mention` token value against active bots. Returns the bot's `@handle`
 * label and native avatar payload (or `null` when the token is not a bot mention).
 */
export function resolveComposerBotChip(
  tokenValue: string,
  index: ReadonlyMap<string, ComposerBotMentionTarget> | null,
  theme: MobileThemeVariables,
): ResolvedComposerBotChip | null {
  if (index === null) return null;
  const bot = index.get(normalizeMentionKey(tokenValue));
  if (!bot) return null;

  const { fallbackKind, ...faceFields } = buildFallbackFace(bot, theme);
  const localUri = isDirectLocalAvatarUri(bot.avatarImageUri) ? bot.avatarImageUri.trim() : null;
  const label = `@${bot.handle.normalize("NFC")}`;

  if (localUri !== null) {
    return {
      label,
      iconUri: localUri,
      botAvatar: {
        kind: "image",
        crop: normalizeBotAvatarCrop(bot.avatarCrop),
        ...faceFields,
      },
    };
  }

  return {
    label,
    iconUri: null,
    botAvatar: {
      kind: fallbackKind,
      ...faceFields,
    },
  };
}
