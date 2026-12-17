import type { ChannelPlatform } from "@goat2/client/bot-channels";
import type { ReactNode } from "react";
import { Pressable, StyleSheet, Text, View } from "react-native";
import Svg, { Path } from "react-native-svg";
import { withUniwind } from "uniwind";

const ThemedPath = withUniwind(Path);

/**
 * Monochrome 24x24 vector glyphs (`strokeWidth={1.75}`, `currentColor`) shared across Mobile GOAT
 * Bot surfaces. Keeps every chip and row inline without tinted icon-tile boxes (FE-ICON-TILE-01).
 */
export type MobileBotSvgIconName =
  | "laptop"
  | "server"
  | "cpu"
  | "clock"
  | "sparkles"
  | "pencil"
  | "code"
  | "repeat"
  | "sliders"
  | "message"
  | "briefcase"
  | "book"
  | "image"
  | "video"
  | "file-code"
  | "file-text"
  | "archive"
  | "file"
  | "alert-circle"
  | "wifi-off"
  | "refresh"
  | "check-circle"
  | "pin"
  | "layers";

export type MobileBotFileIconName =
  | "image"
  | "video"
  | "file-code"
  | "file-text"
  | "archive"
  | "file";

export const ICON_PATHS: Readonly<Record<MobileBotSvgIconName, ReadonlyArray<string>>> = {
  laptop: ["M4 6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v9H4V6z", "M2 18h20"],
  server: [
    "M4 5a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V5z",
    "M4 15a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-4z",
    "M8 7h.01",
    "M8 17h.01",
  ],
  cpu: [
    "M7 7h10v10H7z",
    "M10 10h4v4h-4z",
    "M9 3v4",
    "M15 3v4",
    "M9 17v4",
    "M15 17v4",
    "M3 9h4",
    "M3 15h4",
    "M17 9h4",
    "M17 15h4",
  ],
  clock: ["M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z", "M12 7v5l3 2"],
  sparkles: [
    "M12 3l1.7 5.3L19 10l-5.3 1.7L12 17l-1.7-5.3L5 10l5.3-1.7L12 3z",
    "M19 16l.8 2.2L22 19l-2.2.8L19 22l-.8-2.2L16 19l2.2-.8L19 16z",
  ],
  pencil: ["M4 20h4l10.5-10.5a2.1 2.1 0 0 0-3-3L5 17v3z", "M13.5 6.5l4 4"],
  code: ["M8 8l-4 4 4 4", "M16 8l4 4-4 4", "M14 5l-4 14"],
  repeat: [
    "M17 2l4 4-4 4",
    "M3 11V9a3 3 0 0 1 3-3h15",
    "M7 22l-4-4 4-4",
    "M21 13v2a3 3 0 0 1-3 3H3",
  ],
  sliders: ["M4 6h16", "M4 12h16", "M4 18h16", "M8 4v4", "M16 10v4", "M11 16v4"],
  message: ["M4 6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H9l-5 4V6z"],
  briefcase: [
    "M4 9a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V9z",
    "M9 7V5a2 2 0 0 1 2-2h2a2 2 0 0 1 2 2v2",
  ],
  book: ["M4 5a2 2 0 0 1 2-2h12v16H6a2 2 0 0 0-2 2V5z", "M6 19h12", "M8 7h6"],
  image: [
    "M4 6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6z",
    "M9 9.5a1 1 0 1 0 0 .01",
    "M5 17l4.5-4.5a1.5 1.5 0 0 1 2.1 0L16 17",
    "M14 15l1.5-1.5a1.5 1.5 0 0 1 2.1 0L19 15",
  ],
  video: [
    "M3 7a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z",
    "M16 10l5-3v10l-5-3v-4z",
  ],
  "file-code": [
    "M6 3h8l5 5v11a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z",
    "M14 3v5h5",
    "M10 13l-2 2 2 2",
    "M14 13l2 2-2 2",
  ],
  "file-text": [
    "M6 3h8l5 5v11a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z",
    "M14 3v5h5",
    "M8 13h8",
    "M8 17h5",
  ],
  archive: ["M4 5h16v4H4V5z", "M6 9v10a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2V9", "M10 13h4"],
  file: ["M6 3h8l5 5v11a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z", "M14 3v5h5"],
  "alert-circle": ["M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z", "M12 8v5", "M12 16h.01"],
  "wifi-off": [
    "M3 3l18 18",
    "M8.5 16.5a5 5 0 0 1 7 0",
    "M5 13a10 10 0 0 1 5.2-2.6",
    "M15.8 10.9A10 10 0 0 1 19 13",
    "M12 19h.01",
  ],
  refresh: [
    "M20 11a8 8 0 0 0-14.5-4.6L4 8",
    "M4 4v4h4",
    "M4 13a8 8 0 0 0 14.5 4.6L20 16",
    "M20 20v-4h-4",
  ],
  "check-circle": ["M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z", "M8.5 12.5l2.3 2.3 4.7-5.1"],
  pin: [
    "M14 4l6 6-2 2-3-1-4 4 1 3-2 2-3.5-3.5L3 20l3.5-3.5L3 13l2-2 3 1 4-4-1-3 2-2z",
  ],
  layers: ["M12 4l8 4-8 4-8-4 8-4z", "M4 12l8 4 8-4", "M4 16l8 4 8-4"],
};

const IMAGE_EXT = /\.(png|jpe?g|gif|webp|heic|heif|avif|svg|bmp|tiff?)$/i;
const VIDEO_AUDIO_EXT = /\.(mp4|mov|m4v|webm|mkv|avi|mp3|m4a|wav|aac|flac|ogg|opus)$/i;
const CODE_EXT =
  /\.(ts|tsx|js|jsx|mjs|cjs|rs|py|go|swift|kt|java|c|cpp|h|hpp|rb|sh|zsh|bash|json|ya?ml|toml|xml|html|css|scss|sql|graphql)$/i;
const DOC_EXT = /\.(pdf|mdx?|txt|rtf|docx?|pages|csv|tsv|xlsx?|pptx?|key)$/i;
const ARCHIVE_EXT = /\.(zip|tar|gz|tgz|bz2|xz|7z|rar|dmg|pkg)$/i;

/** Classifies a Library file path into one of 6 monochrome file-type icons. */
export function classifyLibraryFileIcon(relativePath: string): MobileBotFileIconName {
  if (IMAGE_EXT.test(relativePath)) return "image";
  if (VIDEO_AUDIO_EXT.test(relativePath)) return "video";
  if (CODE_EXT.test(relativePath)) return "file-code";
  if (DOC_EXT.test(relativePath)) return "file-text";
  if (ARCHIVE_EXT.test(relativePath)) return "archive";
  return "file";
}

export function MobileBotSvgIcon(props: {
  readonly name: MobileBotSvgIconName;
  readonly size?: number;
  readonly colorClassName?: string;
  readonly testID?: string;
}) {
  const size = props.size ?? 15;
  const colorClassName = props.colorClassName ?? "accent-icon-muted";
  const paths = ICON_PATHS[props.name];
  return (
    <Svg
      testID={props.testID}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      accessible={false}
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
    >
      {paths.map((d, index) => (
        <ThemedPath
          key={index}
          d={d}
          colorClassName={colorClassName}
          fill="none"
          stroke="currentColor"
          strokeWidth={1.75}
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      ))}
    </Svg>
  );
}

/** Slack's brand colours, part of its mark (a brand asset is the one place a fixed colour belongs). */
const SLACK_MARK: ReadonlyArray<{ readonly d: string; readonly fill: string }> = [
  { fill: "#E01E5A", d: "M25.8 77.6c0 7.1-5.8 12.9-12.9 12.9S0 84.7 0 77.6s5.8-12.9 12.9-12.9h12.9v12.9zm6.5 0c0-7.1 5.8-12.9 12.9-12.9s12.9 5.8 12.9 12.9v32.3c0 7.1-5.8 12.9-12.9 12.9s-12.9-5.8-12.9-12.9V77.6z" },
  { fill: "#36C5F0", d: "M45.2 25.8c-7.1 0-12.9-5.8-12.9-12.9S38.1 0 45.2 0s12.9 5.8 12.9 12.9v12.9H45.2zm0 6.5c7.1 0 12.9 5.8 12.9 12.9s-5.8 12.9-12.9 12.9H12.9C5.8 58.1 0 52.3 0 45.2s5.8-12.9 12.9-12.9h32.3z" },
  { fill: "#2EB67D", d: "M97 45.2c0-7.1 5.8-12.9 12.9-12.9s12.9 5.8 12.9 12.9-5.8 12.9-12.9 12.9H97V45.2zm-6.5 0c0 7.1-5.8 12.9-12.9 12.9s-12.9-5.8-12.9-12.9V12.9C64.7 5.8 70.5 0 77.6 0s12.9 5.8 12.9 12.9v32.3z" },
  { fill: "#ECB22E", d: "M77.6 97c7.1 0 12.9 5.8 12.9 12.9s-5.8 12.9-12.9 12.9-12.9-5.8-12.9-12.9V97h12.9zm0-6.5c-7.1 0-12.9-5.8-12.9-12.9s5.8-12.9 12.9-12.9h32.3c7.1 0 12.9 5.8 12.9 12.9s-5.8 12.9-12.9 12.9H77.6z" },
];

/** Slack's logo (the four-colour hash mark), the same mark the web app shows; decorative, the text beside it says Slack. */
export function MobileSlackLogo(props: { readonly size?: number; readonly testID?: string }) {
  const size = props.size ?? 16;
  return (
    <Svg
      testID={props.testID}
      width={size}
      height={size}
      viewBox="0 0 122.8 122.8"
      accessible={false}
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
    >
      {SLACK_MARK.map((part) => (
        <Path key={part.fill} d={part.d} fill={part.fill} />
      ))}
    </Svg>
  );
}

/** Discord's brand mark (blurple Clyde silhouette); decorative, the text beside it says Discord. */
export function MobileDiscordLogo(props: { readonly size?: number; readonly testID?: string }) {
  const size = props.size ?? 16;
  return (
    <Svg
      testID={props.testID}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      accessible={false}
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
    >
      <Path
        fill="#5865F2"
        d="M20.317 4.37a19.791 19.791 0 0 0-4.885-1.515.074.074 0 0 0-.079.037c-.21.375-.444.864-.608 1.25a18.27 18.27 0 0 0-5.487 0 12.64 12.64 0 0 0-.617-1.25.077.077 0 0 0-.079-.037A19.736 19.736 0 0 0 3.677 4.37a.07.07 0 0 0-.032.027C.533 9.046-.32 13.58.099 18.057a.082.082 0 0 0 .031.057 19.9 19.9 0 0 0 5.993 3.03.078.078 0 0 0 .084-.028c.462-.63.874-1.295 1.226-1.994a.076.076 0 0 0-.041-.106 13.107 13.107 0 0 1-1.872-.892.077.077 0 0 1-.008-.128 10.2 10.2 0 0 0 .372-.292.074.074 0 0 1 .077-.01c3.928 1.793 8.18 1.793 12.061 0a.074.074 0 0 1 .078.01c.12.098.246.198.373.292a.077.077 0 0 1-.006.127 12.299 12.299 0 0 1-1.873.892.077.077 0 0 0-.041.107c.36.698.772 1.362 1.225 1.993a.076.076 0 0 0 .084.028 19.839 19.839 0 0 0 6.002-3.03.077.077 0 0 0 .032-.054c.5-5.177-.838-9.674-3.549-13.66a.061.061 0 0 0-.031-.028zM8.02 15.33c-1.183 0-2.157-1.085-2.157-2.419 0-1.333.956-2.419 2.157-2.419 1.21 0 2.176 1.096 2.157 2.42 0 1.333-.956 2.418-2.157 2.418zm7.975 0c-1.183 0-2.157-1.085-2.157-2.419 0-1.333.955-2.419 2.157-2.419 1.21 0 2.176 1.096 2.157 2.42 0 1.333-.946 2.418-2.157 2.418z"
      />
    </Svg>
  );
}

/** Telegram's brand mark (sky-blue circle + paper plane); decorative, the text beside it says Telegram. */
export function MobileTelegramLogo(props: { readonly size?: number; readonly testID?: string }) {
  const size = props.size ?? 16;
  return (
    <Svg
      testID={props.testID}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      accessible={false}
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
    >
      <Path
        fill="#26A5E4"
        d="M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20z"
      />
      <Path
        fill="#FFFFFF"
        d="M16.95 7.56a.75.75 0 0 1 .98.84l-1.56 7.52a.75.75 0 0 1-1.18.45l-2.34-1.73-1.2 1.15a.5.5 0 0 1-.85-.34v-2.17l4.66-4.23c.16-.14-.04-.35-.21-.23l-5.76 3.63-2.25-.7c-.49-.16-.5-.86-.01-1.04l9.72-3.15z"
      />
    </Svg>
  );
}

/** Renders the brand SVG mark for one bot channel platform. */
export function MobileChannelPlatformLogo(props: {
  readonly platform: ChannelPlatform;
  readonly size?: number;
  readonly testID?: string;
}) {
  switch (props.platform) {
    case "slack":
      return <MobileSlackLogo size={props.size} testID={props.testID} />;
    case "discord":
      return <MobileDiscordLogo size={props.size} testID={props.testID} />;
    case "telegram":
      return <MobileTelegramLogo size={props.size} testID={props.testID} />;
  }
}

/**
 * Quiet monochrome hairline chip for status, machine, model, or cadence metadata.
 * Neutral surface + 1px border, optional 14px SVG glyph or semantic status dot.
 */
export function MobileBotMetaChip(props: {
  readonly label: string;
  readonly icon?: MobileBotSvgIconName;
  readonly dotClassName?: string;
  readonly iconColorClassName?: string;
  readonly textClassName?: string;
  readonly className?: string;
  readonly testID?: string;
}) {
  return (
    <View
      testID={props.testID}
      className={
        props.className ??
        "flex-row items-center gap-1.5 self-start rounded-full border border-border bg-grouped-card px-2.5 py-0.5"
      }
    >
      {props.dotClassName ? (
        <View
          accessibilityElementsHidden
          importantForAccessibility="no"
          className={`size-2 rounded-full ${props.dotClassName}`}
        />
      ) : null}
      {props.icon ? (
        <MobileBotSvgIcon
          name={props.icon}
          size={14}
          colorClassName={props.iconColorClassName ?? "accent-icon-muted"}
        />
      ) : null}
      <Text
        numberOfLines={1}
        className={props.textClassName ?? "shrink text-xs text-foreground-muted"}
      >
        {props.label}
      </Text>
    </View>
  );
}

/**
 * Neutral pill action button (44pt / 48dp minimum touch target, monochrome icon, zero chromatic fill per
 * FE-COLOR-RESTRAINT-01). The 36pt pill is the sheet's own surface with a hairline rim, so it reads as one crisp
 * control on a grouped card instead of a second outline in the card's colour.
 */
export function MobileBotActionChip(props: {
  readonly label: string;
  readonly icon?: MobileBotSvgIconName;
  /** A brand mark before the label in place of a glyph (Slack's logo on Connect Slack). */
  readonly leading?: ReactNode;
  readonly onPress?: (() => void) | undefined;
  readonly disabled?: boolean;
  readonly accessibilityLabel?: string;
  readonly testID?: string;
}) {
  return (
    <Pressable
      testID={props.testID}
      accessibilityRole="button"
      accessibilityLabel={props.accessibilityLabel}
      accessibilityState={{ disabled: props.disabled }}
      disabled={props.disabled}
      onPress={props.onPress}
      className="min-h-[44px] min-w-[44px] self-start justify-center active:opacity-75 android:min-h-[48px] android:min-w-[48px]"
    >
      <View
        className={`min-h-[36px] flex-row items-center justify-center gap-1.5 rounded-full border-input-border bg-screen px-3.5 ${props.disabled ? "opacity-45" : ""}`}
        style={{ borderWidth: StyleSheet.hairlineWidth }}
      >
        {props.leading ?? null}
        {props.icon ? (
          <MobileBotSvgIcon name={props.icon} size={15} colorClassName="accent-icon" />
        ) : null}
        <Text className="text-sm font-medium text-foreground">{props.label}</Text>
      </View>
    </Pressable>
  );
}
