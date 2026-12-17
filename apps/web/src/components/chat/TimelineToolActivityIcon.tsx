import {
  type EnvironmentId,
  type ToolActivityIcon,
  type ToolActivityNativeAppReference,
} from "@goat2/contracts";
import { toolActivityFaviconUrl } from "@goat2/shared/favicon";
import { getProjectFaviconCacheKey } from "@goat2/shared/projectFavicon";
import { type ReactNode, use, useState } from "react";
import { useAssetUrlState } from "../../assets/assetUrls";
import { cn } from "~/lib/utils";
import { TimelineRowCtx } from "./timelineRowContext";
import "./TimelineWorkLog.css";

export const failedToolIconClassName = "text-tool-error-icon/40";
export const WORK_LOG_GLYPH_CLASS = "work-log-glyph block shrink-0";

export function toolIconAcceptsTint(toolIcon: ToolActivityIcon | undefined): boolean {
  return toolIcon === undefined;
}

export type WorkEntryIconName =
  | "bot"
  | "brain"
  | "browser"
  | "check"
  | "circle-alert"
  | "computer"
  | "code"
  | "device"
  | "eye"
  | "folder"
  | "globe"
  | "hammer"
  | "message-circle"
  | "search"
  | "square-pen"
  | "terminal"
  | "pull-request"
  | "t3-code"
  | "wrench"
  | "x"
  | "zap";

export type WorkLogGlyphKind =
  | "command"
  | "thought"
  | "orchestration"
  | "file"
  | "edit"
  | "search";

/**
 * Maps a work-log icon name to one of the 6 canonical Recessed Precision micro-glyph kinds
 * (`INV-09`), or `null` for status/prompt icons that must never collapse into a mid-dot run.
 */
export function workIconNameToGlyphKind(name: WorkEntryIconName): WorkLogGlyphKind | null {
  switch (name) {
    case "terminal":
    case "code":
      return "command";
    case "brain":
      return "thought";
    case "t3-code":
    case "bot":
    case "hammer":
    case "wrench":
    case "zap":
    case "pull-request":
    case "device":
    case "computer":
      return "orchestration";
    case "eye":
    case "folder":
      return "file";
    case "square-pen":
      return "edit";
    case "search":
    case "globe":
    case "browser":
      return "search";
    case "circle-alert":
    case "message-circle":
    case "check":
    case "x":
      return null;
  }
}

export function WorkLogMidDot() {
  return <span data-work-glyph-dedup="true" aria-hidden="true" className="work-log-mid-dot" />;
}

export function ToolActivityIconView(props: {
  icon: ToolActivityIcon | undefined;
  fallbackName: WorkEntryIconName;
  className: string;
  muted: boolean;
}) {
  const { resolvedTheme } = use(TimelineRowCtx);
  if (!props.icon) {
    return <WorkEntryIcon name={props.fallbackName} className={props.className} />;
  }
  if (props.icon._tag === "website") {
    const src = toolActivityFaviconUrl(props.icon, resolvedTheme, 32);
    return src ? (
      <ToolActivityImageIcon
        key={src}
        cacheKey={src}
        src={src}
        fallback={<WorkEntryIcon name={props.fallbackName} className={props.className} />}
        className={props.className}
        muted={props.muted}
      />
    ) : (
      <WorkEntryIcon name={props.fallbackName} className={props.className} />
    );
  }
  if (props.icon._tag === "themed-logo") {
    const src =
      resolvedTheme === "dark"
        ? (props.icon.logoUrlDark ?? props.icon.logoUrl)
        : props.icon.logoUrl;
    return (
      <ToolActivityImageIcon
        key={src}
        cacheKey={src}
        src={src}
        fallback={<WorkEntryIcon name={props.fallbackName} className={props.className} />}
        className={props.className}
        muted={props.muted}
      />
    );
  }
  return (
    <NativeAppToolActivityIcon
      app={props.icon.app}
      fallbackName={props.fallbackName}
      className={cn(props.className, "size-5")}
      muted={props.muted}
    />
  );
}

function NativeAppToolActivityIcon(props: {
  app: ToolActivityNativeAppReference;
  fallbackName: WorkEntryIconName;
  className: string;
  muted: boolean;
}) {
  const { activeThreadEnvironmentId } = use(TimelineRowCtx);
  return (
    <NativeAppIcon
      environmentId={activeThreadEnvironmentId}
      app={props.app}
      className={props.className}
      muted={props.muted}
      fallback={<WorkEntryIcon name={props.fallbackName} className={props.className} />}
    />
  );
}

/**
 * A native app's icon as its environment's host draws it, the one timeline rows show; `fallback`
 * until it loads, and when the host has none. `bare` drops the tile behind it.
 */
export function NativeAppIcon(props: {
  environmentId: EnvironmentId;
  app: ToolActivityNativeAppReference;
  className: string;
  fallback: ReactNode;
  muted?: boolean;
  bare?: boolean;
}) {
  const asset = useAssetUrlState(props.environmentId, {
    _tag: "native-app-icon",
    app: props.app,
  });
  if (asset._tag !== "Success") return props.fallback;
  const cacheKey = getProjectFaviconCacheKey(
    props.environmentId,
    JSON.stringify(props.app),
    asset.url,
  );
  return (
    <ToolActivityImageIcon
      key={cacheKey}
      cacheKey={cacheKey}
      src={asset.url}
      fallback={props.fallback}
      className={props.className}
      muted={props.muted ?? false}
      bare={props.bare ?? false}
    />
  );
}

const loadedToolActivityIconSrcs = new Map<string, string>();

function ToolActivityImageIcon(props: {
  cacheKey: string;
  src: string;
  fallback: ReactNode;
  className: string;
  muted: boolean;
  bare?: boolean;
}) {
  const [displayedSrc, setDisplayedSrc] = useState<string | null>(
    () => loadedToolActivityIconSrcs.get(props.cacheKey) ?? null,
  );
  const isLoading = displayedSrc !== props.src;
  const handleLoadError = (failedSrc: string) => {
    if (loadedToolActivityIconSrcs.get(props.cacheKey) === failedSrc) {
      loadedToolActivityIconSrcs.delete(props.cacheKey);
    }
    setDisplayedSrc((currentSrc) => (currentSrc === failedSrc ? null : currentSrc));
  };
  return (
    <>
      {displayedSrc === null ? props.fallback : null}
      {displayedSrc ? (
        <span
          className={cn(
            props.className,
            "inline-block overflow-hidden",
            !props.bare && "rounded-xs bg-background",
            props.muted && "dark:opacity-70",
          )}
        >
          <img
            src={displayedSrc}
            alt=""
            aria-hidden
            decoding="async"
            referrerPolicy="no-referrer"
            className={cn("block size-full object-contain", props.muted && "light:brightness-70")}
            onError={() => handleLoadError(displayedSrc)}
          />
        </span>
      ) : null}
      {isLoading ? (
        <img
          src={props.src}
          alt=""
          aria-hidden
          decoding="async"
          referrerPolicy="no-referrer"
          className="hidden"
          onLoad={() => {
            loadedToolActivityIconSrcs.set(props.cacheKey, props.src);
            setDisplayedSrc(props.src);
          }}
          onError={() => handleLoadError(props.src)}
        />
      ) : null}
    </>
  );
}

function MicroGlyphSvg({
  glyph,
  className,
  children,
}: {
  glyph: string;
  className: string;
  children: ReactNode;
}) {
  return (
    <svg
      data-work-glyph={glyph}
      viewBox="0 0 14 14"
      width="14"
      height="14"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      className={cn(WORK_LOG_GLYPH_CLASS, className)}
    >
      {children}
    </svg>
  );
}

/**
 * Dedicated 14px / 1.5px stroke work-log micro-glyphs (Phase 09, INV-09):
 * 1. Command (`›_` prompt chevron)
 * 2. Thought (subtle outer ring + center dot)
 * 3. GOAT / MCP orchestration (clean 2-node fan-out)
 * 4. File (minimal folded page)
 * 5. Edit / Diff (`±`)
 * 6. Search / Web (minimal magnifier / globe)
 * Plus minimal 14px / 1.5px status & Needs-you prompt glyphs (`alert`, `prompt`, `info`, `error`).
 */
function WorkEntryIcon({ name, className }: { name: WorkEntryIconName; className: string }) {
  switch (name) {
    case "terminal":
    case "code":
      return (
        <MicroGlyphSvg glyph="command" className={className}>
          <path d="M2.75 4.25L6 7L2.75 9.75" />
          <path d="M7.25 10H11.25" />
        </MicroGlyphSvg>
      );
    case "brain":
      return (
        <MicroGlyphSvg glyph="thought" className={className}>
          <circle cx="7" cy="7" r="4.75" strokeOpacity="0.55" />
          <circle cx="7" cy="7" r="1.4" fill="currentColor" stroke="none" />
        </MicroGlyphSvg>
      );
    case "t3-code":
    case "bot":
    case "hammer":
    case "wrench":
    case "zap":
    case "pull-request":
    case "device":
    case "computer":
      return (
        <MicroGlyphSvg glyph="orchestration" className={className}>
          <circle cx="3" cy="7" r="1.5" />
          <circle cx="11" cy="3.75" r="1.5" />
          <circle cx="11" cy="10.25" r="1.5" />
          <path d="M4.5 6.4L9.5 4.35" />
          <path d="M4.5 7.6L9.5 9.65" />
        </MicroGlyphSvg>
      );
    case "eye":
    case "folder":
      return (
        <MicroGlyphSvg glyph="file" className={className}>
          <path d="M3.25 2.25H8.25L10.75 4.75V11.75H3.25Z" />
          <path d="M8.25 2.25V4.75H10.75" />
        </MicroGlyphSvg>
      );
    case "square-pen":
      return (
        <MicroGlyphSvg glyph="edit" className={className}>
          <path d="M7 2.5V8.5" />
          <path d="M4 5.5H10" />
          <path d="M4 11.25H10" />
        </MicroGlyphSvg>
      );
    case "search":
      return (
        <MicroGlyphSvg glyph="search" className={className}>
          <circle cx="6.25" cy="6.25" r="3.75" />
          <path d="M9.1 9.1L11.75 11.75" />
        </MicroGlyphSvg>
      );
    case "globe":
    case "browser":
      return (
        <MicroGlyphSvg glyph="search" className={className}>
          <circle cx="7" cy="7" r="4.75" />
          <path d="M2.5 7H11.5" />
          <ellipse cx="7" cy="7" rx="2.1" ry="4.75" />
        </MicroGlyphSvg>
      );
    case "circle-alert":
      return (
        <MicroGlyphSvg glyph="alert" className={className}>
          <circle cx="7" cy="7" r="5" />
          <path d="M7 4.25V7.25" />
          <circle cx="7" cy="9.6" r="0.8" fill="currentColor" stroke="none" />
        </MicroGlyphSvg>
      );
    case "message-circle":
      return (
        <MicroGlyphSvg glyph="prompt" className={className}>
          <path d="M11.5 6.75A4.5 4.5 0 0 1 5.05 10.8L2.5 11.5L3.2 8.95A4.5 4.5 0 1 1 11.5 6.75Z" />
        </MicroGlyphSvg>
      );
    case "check":
      return (
        <MicroGlyphSvg glyph="info" className={className}>
          <path d="M3 7.25L5.75 10L11 4.25" />
        </MicroGlyphSvg>
      );
    case "x":
      return (
        <MicroGlyphSvg glyph="error" className={className}>
          <path d="M3.75 3.75L10.25 10.25" />
          <path d="M10.25 3.75L3.75 10.25" />
        </MicroGlyphSvg>
      );
  }
}
