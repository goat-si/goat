/**
 * What React Native hands the native Bot Home roster (modules/goat-bot-roster) and what it answers.
 * React Native decides everything: order, labels, colours, avatars and which taps count. The native view
 * draws this model and reports taps. Colours are native colour strings (#RRGGBB, #RRGGBBAA or rgba()).
 */

/** One path of an avatar drawing, in its art's viewBox units. */
export interface RosterPath {
  readonly d: string;
  readonly fill?: string | null;
  readonly stroke?: string | null;
  readonly strokeWidth?: number;
  /** Round line caps and joins. */
  readonly round?: boolean;
  /** SVG matrix(a b c d e f) applied to this path inside the viewBox. */
  readonly transform?: readonly [number, number, number, number, number, number];
}

/** A vector drawing centred in the avatar: its viewBox fills `scale` of the circle. */
export interface RosterArt {
  readonly viewBox: readonly [number, number, number, number];
  readonly scale: number;
  readonly paths: ReadonlyArray<RosterPath>;
}

/** The avatar's circle (or crop): corner radius, fill, the hairline inset fill inside a ring, the ring colour. */
export interface RosterFrame {
  readonly radius: number;
  readonly fill: string | null;
  /** A second fill inset by 1 pt, so a ring on a member's colour stays parted from it. */
  readonly inset: string | null;
  readonly ring: string | null;
}

export type RosterContent =
  | { readonly kind: "art"; readonly art: RosterArt }
  | {
      readonly kind: "picture";
      readonly text: string;
      readonly fontSize: number;
      readonly color: string;
      readonly opacity: number;
    };

/**
 * A bot's avatar at one size. `photo` draws first; when it cannot load (bad file, too large, decode
 * failure) the view draws `content` in `frame`, as GoatBotFaceAvatar falls back on an image error.
 */
export interface RosterAvatar {
  readonly size: number;
  readonly frame: RosterFrame;
  readonly content: RosterContent;
  readonly photo: { readonly uri: string; readonly frame: RosterFrame } | null;
}

export type RosterStatus = "needsYou" | "working" | "plain";

export interface RosterRow {
  /** "main" or the member's bot id; the key taps report. */
  readonly id: string;
  readonly section: "pinned" | "list";
  readonly name: string;
  readonly subtitle: string;
  /** A pinned tile shows its subtitle only when it is the only bot. */
  readonly showSubtitle: boolean;
  readonly status: RosterStatus;
  /** The open button's accessibility label (localized, says the status). */
  readonly label: string;
  readonly needsYouDot: boolean;
  readonly avatar: RosterAvatar;
  readonly pin: { readonly label: string; readonly enabled: boolean } | null;
  readonly unpin: { readonly label: string; readonly text: string } | null;
}

export interface RosterTheme {
  readonly screen: string;
  readonly groupedCard: string;
  readonly foreground: string;
  readonly foregroundMuted: string;
  readonly border: string;
  readonly rowHover: string;
  readonly attention: string;
  readonly statusOnline: string;
  readonly icon: string;
  readonly iconMuted: string;
}

export interface RosterModel {
  /** Changes only with the roster's structure; every tap carries the epoch it was made in. */
  readonly epoch: string;
  /** Real roster data is on screen (not the skeleton, an empty roster or a default face with no profile). */
  readonly populated: boolean;
  /** Where the rows came from, for the first-populated report. */
  readonly source: "kept" | "live" | "none";
  /** React Native's font scale (PixelRatio.getFontScale()), applied to every scalable text size. */
  readonly fontScale: number;
  readonly theme: RosterTheme;
  /** The pin glyph's paths in a 24-unit box, stroked at 1.75 with round caps (MobileBotSvgChips ICON_PATHS.pin). */
  readonly pinIcon: ReadonlyArray<string>;
  /** The "Bots" header over the list section; null when no row is listed. */
  readonly listHeader: string | null;
  /** Show more / Show less under the list; null when six or fewer bots are unpinned. */
  readonly more: { readonly label: string } | null;
  readonly rows: ReadonlyArray<RosterRow>;
}

export type RosterActionKind = "open" | "pin" | "unpin" | "toggleMore";

export interface RosterActionEvent {
  readonly kind: RosterActionKind;
  /** Null for toggleMore. */
  readonly botId: string | null;
  readonly epoch: string;
}

export interface RosterFirstPopulatedEvent {
  readonly rows: number;
  readonly source: RosterModel["source"];
  /** Monotonic: the populated model's props applied to the first frame that showed it. */
  readonly propsToFrameMs: number;
  /** From process start to that frame. */
  readonly sinceProcessStartMs: number;
}

export interface RosterUnsupportedEvent {
  readonly reason: string;
}
