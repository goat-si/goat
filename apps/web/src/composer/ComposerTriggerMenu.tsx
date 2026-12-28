import "../i18n/groups/providers.ts";
import { localizeHostError } from "../i18n/hostErrors";
// Floating composer trigger popover (@ / # / $ / /, W5-S2 + Web-S3).
// Portaled into the [data-v1][data-v1-portal] root (matching v1-lift.py portal convention) and anchored
// cleanly above [data-chat-composer-form="true"].
// Adapted from GOAT v1 apps/web/src/components/chat/ComposerCommandMenu.tsx (@916b5ccc1b2, MIT; docs/PROVENANCE.md).
import { memo, useId, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { createPortal } from "react-dom";
import { useWindowListener } from "../hooks/useGlobalListener.ts";
import { useStableCallback } from "../lib/useLatest.ts";
import {
  BrowserUseIcon,
  ComputerUseIcon,
  PhoneUseIcon,
} from "../components/icons/SurfaceUseIcons.tsx";
import {
  BlocksIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  CpuIcon,
  FileIcon,
  FolderIcon,
  GitForkIcon,
  GitPullRequestArrowIcon,
  InfoIcon,
  LayersIcon,
  LockIcon,
  MessagesSquareIcon,
  PackageIcon,
  PinIcon,
  RotateCcwIcon,
  SettingsIcon,
  ShieldAlertIcon,
  SlidersHorizontalIcon,
  StarIcon,
  TerminalIcon,
  UserRoundIcon,
  type IconComponent,
} from "../components/solar";
import { StillBotFace } from "../face/BotFaceV1.tsx";
import { Badge } from "../components/ui/badge";
import { Spinner } from "../components/ui/spinner";
import { cn } from "../lib/utils";
import { ProviderGlyph } from "@goat2/provider-icons";
import { ProviderDriverKind } from "@goat2/contracts";
import type { SkillSourceKind } from "@goat2/client";
import { renderProviderGlyph } from "../components/chat/ProviderInstanceIcon.tsx";
import { CursorIcon } from "../components/Icons.tsx";
import { PRESETS } from "../providers/catalogMeta.ts";
import { skillPlace, skillPlaceLabel, type SkillPlace } from "./skillHarness.ts";
import { v1PortalRoot } from "../lib/base-ui/portalRoot.ts";
import { useWebT } from "../i18n/index.ts";
import { buildNativeAppIconRef, NativeAppLogo } from "../assets/NativeAppLogo.tsx";
import type { ComposerTriggerKind } from "./composerTriggerEngine.ts";
import { PINNED_SKILLS_MAX, togglePinnedSkill, useLastPinChange, usePinnedSkills } from "./pinnedSkills.ts";
import type {
  ComposerTriggerItem,
  ProviderSkillSourceKind,
} from "./useComposerTriggerSources.ts";

export interface ComposerTriggerMenuProps {
  readonly open: boolean;
  readonly triggerKind: ComposerTriggerKind | null;
  readonly issueSearchAvailable?: boolean;
  readonly items: ReadonlyArray<ComposerTriggerItem>;
  readonly highlightedIndex: number;
  readonly isLoading: boolean;
  readonly emptyMessage: string;
  readonly errorText?: string | undefined;
  readonly onRetrySearch?: (() => void) | undefined;
  readonly onHighlightIndex: (index: number) => void;
  readonly onSelect: (item: ComposerTriggerItem) => void;
  readonly onDismiss: () => void;
  /** Optional explicit anchor element; defaults to closest `[data-chat-composer-form="true"]`. */
  readonly anchorElement?: HTMLElement | null;
}

const SKILL_SOURCE_ICON_BY_KIND: Record<ProviderSkillSourceKind, IconComponent> = {
  builtin: SlidersHorizontalIcon,
  goat: StarIcon,
  app: BlocksIcon,
  repo: FolderIcon,
  project: FolderIcon,
  personal: UserRoundIcon,
  system: SettingsIcon,
  other: PackageIcon,
};

const SHARED_ICONS: Readonly<Record<string, IconComponent>> = { workspace: FolderIcon, goat: StarIcon, agents: LayersIcon, builtIn: SlidersHorizontalIcon };
/** Marks drawn in brand colors, which only ProviderGlyph fills. */
const BRAND_MARKS: ReadonlySet<string> = new Set(["antigravity", "claude", "codex"]);
/** Harnesses that share the mark of another driver kind. */
const MARK_DRIVER: ReadonlyMap<string, string> = new Map([["opencode2", "opencode"], ["devin", "devinCloud"]]);

/** The mark of one place, 14 px. A harness without a mark gets the neutral provider glyph, never initials. */
function SkillPlaceMark({ place }: { readonly place: SkillPlace }) {
  const Shared = Object.hasOwn(SHARED_ICONS, place) ? SHARED_ICONS[place] : undefined;
  if (Shared) return <Shared className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />;
  if (place === "cursor") return <CursorIcon className="size-3.5 shrink-0" aria-hidden="true" />;
  const preset = PRESETS.find((entry) => entry.id === place);
  if (preset) return <img src={preset.iconUrl} alt="" className="size-3.5 shrink-0" />;
  return (
    <span data-skill-harness-mark={place} className="inline-flex size-3.5 shrink-0 items-center justify-center" aria-hidden="true">
      {BRAND_MARKS.has(place) ? <ProviderGlyph driver={place} size={14} /> : renderProviderGlyph({ driverKind: ProviderDriverKind.make(MARK_DRIVER.get(place) ?? place), x: 0, y: 0, size: 14 })}
    </span>
  );
}

function placeName(place: SkillPlace, t: ReturnType<typeof useWebT>): string {
  if (place === "workspace") return t("details.workspace");
  if (place === "agents") return t("settings.group.agents");
  if (place === "builtIn") return t("composer.sourceBuiltIn");
  return skillPlaceLabel(place);
}

interface SkillOriginProps {
  readonly source: SkillSourceKind;
  readonly harnessId?: string | undefined;
  readonly pluginName?: string | undefined;
  readonly alsoIn?: ReadonlyArray<SkillPlace> | undefined;
}

/** The end of a skill row. Plugin and "+N" show only when there is something to say; the highlighted row names the places. */
function SkillOrigin({ source, harnessId, pluginName, alsoIn }: SkillOriginProps) {
  const t = useWebT();
  const place = skillPlace({ source, harnessId });
  const others = alsoIn && alsoIn.length > 0 ? t("composer.alsoIn", { sources: alsoIn.map((other) => placeName(other, t)).join(", ") }) : null;
  return (
    <span className="ms-auto flex min-w-0 shrink-0 items-center gap-1.5 text-xs text-muted-foreground">
      {pluginName ? (
        <span data-skill-plugin="" className="flex max-w-32 min-w-0 items-center gap-1 group-data-highlighted/row:max-w-56 max-sm:hidden">
          <BlocksIcon className="size-3 shrink-0" aria-hidden="true" />
          <span className="truncate">{pluginName}</span>
        </span>
      ) : null}
      <Badge size="sm" variant="secondary" data-skill-source-badge={place}>
        {placeName(place, t)}
      </Badge>
      {others && alsoIn ? (
        <span data-skill-also-in="" className="tabular-nums">
          <span aria-hidden="true" className="group-data-highlighted/row:hidden">+{alsoIn.length}</span>
          <span className="sr-only group-data-highlighted/row:not-sr-only group-data-highlighted/row:block group-data-highlighted/row:max-w-56 group-data-highlighted/row:truncate max-sm:group-data-highlighted/row:max-w-24">{others}</span>
        </span>
      ) : null}
    </span>
  );
}

function menuAriaLabel(
  kind: ComposerTriggerKind | null,
  t: ReturnType<typeof useWebT>,
  hasIssues: boolean,
): string {
  switch (kind) {
    case "path":
      return t("composer.mentionAria");
    case "skill":
      return t("composer.insertSkill");
    case "slash-command":
      return t("composer.slashCommands");
    case "pull-request":
      return t(hasIssues ? "composer.pr.issuesAriaLabel" : "composer.pr.ariaLabel");
    default:
      return t("composer.suggestions");
  }
}

function localizedGroupLabel(category: string, t: ReturnType<typeof useWebT>): string {
  const keys = {
    "Pinned": "composer.groupPinned", "Issues": "pullRequestPanel.issues", "Pull requests": "composer.pr.groupHeader", "Skills": "composer.groupSkills", "Commands": "composer.groupCommands",
    "Global & Workspace": "composer.groupGlobalWorkspace", "Agents": "settings.group.agents", "Built-in": "composer.groupBuiltIn",
    "Other harnesses": "composer.groupOtherHarnesses", "Global skills": "settings.skillsMcp.globalSkillsTitle",
    "Provider skills": "composer.groupProviderSkills", "Built-in skills": "composer.groupBuiltinSkills",
    "Bots": "nav.bots", "Recent": "composer.groupRecent", "Files & folders": "composer.groupFiles", "Open tabs": "composer.groupTabs",
    "Models": "providers.models.title", "Threads": "nav.threads", "Apps": "composer.groupApps",
    "Windows": "composer.groupWindows", "Capabilities": "composer.groupCapabilities", "Categories": "composer.groupCategories",
  } as const;
  const key = keys[category as keyof typeof keys];
  return key ? t(key) : category;
}

function ItemIcon({ item }: { readonly item: ComposerTriggerItem }) {
  const iconClass = "size-3.5 shrink-0 text-muted-foreground";
  switch (item.kind) {
    case "bot":
      return <StillBotFace face={item.face} main={item.main} size={16} />;
    case "capability":
      return item.capability === "browser" ? (
        <BrowserUseIcon className={iconClass} aria-hidden="true" />
      ) : item.capability === "phone" ? (
        <PhoneUseIcon className={iconClass} aria-hidden="true" />
      ) : (
        <ComputerUseIcon className={iconClass} aria-hidden="true" />
      );
    case "path":
      return item.pathKind === "directory" ? (
        <FolderIcon className={iconClass} aria-hidden="true" />
      ) : (
        <FileIcon className={iconClass} aria-hidden="true" />
      );
    case "app":
      return (
        <span className="relative inline-flex shrink-0 items-center justify-center">
          <NativeAppLogo
            app={buildNativeAppIconRef({
              bundlePath: item.bundlePath,
              bundleId: item.bundleId,
              name: item.name,
            })}
            iconUrl={item.iconUrl}
            className="size-3.5"
            fallback={<ComputerUseIcon className={iconClass} aria-hidden="true" />}
          />
          {item.running ? (
            <span
              data-app-running="true"
              className="absolute -right-0.5 -bottom-0.5 size-1.5 rounded-full bg-(--fg-muted) ring-1 ring-popover"
              aria-hidden="true"
            />
          ) : null}
        </span>
      );
    case "window":
      return (
        <NativeAppLogo
          app={buildNativeAppIconRef({
            bundlePath: item.bundlePath,
            bundleId: item.bundleId,
            name: item.appName,
          })}
          iconUrl={item.iconUrl}
          className="size-3.5"
          fallback={<BrowserUseIcon className={iconClass} aria-hidden="true" />}
        />
      );
    case "category":
      switch (item.prefix) {
        case "@skill:":
          return <LayersIcon className={iconClass} aria-hidden="true" />;
        case "@app:":
          return <ComputerUseIcon className={iconClass} aria-hidden="true" />;
        case "@file:":
          return <FolderIcon className={iconClass} aria-hidden="true" />;
        case "@thread:":
          return <MessagesSquareIcon className={iconClass} aria-hidden="true" />;
        case "@tab:":
          return <BrowserUseIcon className={iconClass} aria-hidden="true" />;
      }
      return <LayersIcon className={iconClass} aria-hidden="true" />;
    case "cua-notice":
      return <ShieldAlertIcon className="size-3.5 shrink-0 text-(--signal-warning)" aria-hidden="true" />;
    case "tab":
      return <BrowserUseIcon className={iconClass} aria-hidden="true" />;
    case "thread":
      return <MessagesSquareIcon className={iconClass} aria-hidden="true" />;
    case "model":
      return <CpuIcon className={iconClass} aria-hidden="true" />;
    case "skill": {
      if (item.catalogSource) return <SkillPlaceMark place={skillPlace({ source: item.catalogSource, harnessId: item.harnessId })} />;
      const SkillIcon = SKILL_SOURCE_ICON_BY_KIND[item.sourceKind];
      return <SkillIcon className={iconClass} aria-hidden="true" />;
    }
    case "skill-harness-group":
      return <SkillPlaceMark place={item.harness} />;
    case "slash-command":
      if (item.command === "side") {
        return <MessagesSquareIcon className={iconClass} aria-hidden="true" />;
      }
      if (item.command === "fork") {
        return <GitForkIcon className={iconClass} aria-hidden="true" />;
      }
      if (item.command === "clear") {
        return <RotateCcwIcon className={iconClass} aria-hidden="true" />;
      }
      if (item.command === "secret") {
        return <LockIcon className={iconClass} aria-hidden="true" />;
      }
      if (item.command === "status") {
        return <InfoIcon className={iconClass} aria-hidden="true" />;
      }
      return <TerminalIcon className={iconClass} aria-hidden="true" />;
    case "provider-slash-command":
      return <TerminalIcon className={iconClass} aria-hidden="true" />;
    case "issue":
      return <InfoIcon className={iconClass} aria-hidden="true" />;
    case "pull-request":
      return <GitPullRequestArrowIcon className={iconClass} aria-hidden="true" />;
  }
}

/** The scope badge of a host without a skill catalog. */
function SkillSourceBadge(props: {
  readonly kind: ProviderSkillSourceKind;
  readonly showSkillSuffix: boolean;
}) {
  const t = useWebT();
  const Icon = SKILL_SOURCE_ICON_BY_KIND[props.kind];
  const sourceKeys = { builtin: "composer.sourceBuiltIn", app: "fleetUpdates.dialog.badgeApp", repo: "composer.sourceRepo", project: "settings.projects.projectLabel", personal: "composer.sourcePersonal", system: "composer.sourceSystem", other: "common.secretsScopesProvider" } as const;
  const sourceLabel = props.kind === "goat" ? "GOAT" : t(sourceKeys[props.kind]);
  return (
    <Badge
      className="ms-auto shrink-0"
      size="sm"
      variant="secondary"
      data-skill-source-badge={props.kind}
    >
      <Icon aria-hidden="true" className="text-current" />
      {props.showSkillSuffix ? t("composer.providerSkill", { provider: sourceLabel }) : sourceLabel}
    </Badge>
  );
}

interface ItemGroup {
  readonly category: string;
  readonly entries: ReadonlyArray<{ readonly item: ComposerTriggerItem; readonly flatIndex: number }>;
}

function groupTriggerItems(items: ReadonlyArray<ComposerTriggerItem>): ReadonlyArray<ItemGroup> {
  const groups: Array<{
    category: string;
    entries: Array<{ item: ComposerTriggerItem; flatIndex: number }>;
  }> = [];
  for (let i = 0; i < items.length; i += 1) {
    const item = items[i];
    if (!item) continue;
    const last = groups.at(-1);
    if (last && last.category === item.category) {
      last.entries.push({ item, flatIndex: i });
    } else {
      groups.push({ category: item.category, entries: [{ item, flatIndex: i }] });
    }
  }
  return groups;
}

interface AnchorRect {
  readonly left: number;
  readonly width: number;
  readonly bottom: number;
}

function computeAnchorRect(anchor: HTMLElement | null): AnchorRect | null {
  if (!anchor || typeof window === "undefined") return null;
  const rect = anchor.getBoundingClientRect();
  if (rect.width <= 0 && rect.height <= 0) {
    return null;
  }
  return {
    left: Math.max(8, rect.left),
    width: Math.min(rect.width, Math.max(240, window.innerWidth - 16)),
    bottom: Math.max(8, window.innerHeight - rect.top + 6),
  };
}

interface TriggerMenuRowProps {
  readonly item: ComposerTriggerItem;
  readonly flatIndex: number;
  readonly optionId: string;
  readonly isHighlighted: boolean;
  readonly setSize: number;
  readonly triggerKind: ComposerTriggerKind | null;
  /** A skill row's pin; null for the other rows. */
  readonly pin: "pinned" | "free" | "full" | null;
  readonly onHighlightIndex: (index: number) => void;
  readonly onSelect: (item: ComposerTriggerItem) => void;
}

// One row, memoized: moving the highlight renders the two rows it leaves and enters.
const TriggerMenuRow = memo(function TriggerMenuRow(props: TriggerMenuRowProps) {
  const { item, flatIndex, optionId, isHighlighted, setSize, triggerKind, pin, onHighlightIndex, onSelect } = props;
  const t = useWebT();
  if (item.kind === "skill-harness-group") {
    const ChevronIcon = item.expanded ? ChevronDownIcon : ChevronRightIcon;
    return (
      <button
        id={optionId}
        type="button"
        role="option"
        aria-selected={isHighlighted}
        aria-setsize={setSize}
        aria-posinset={flatIndex + 1}
        aria-expanded={item.expanded}
        data-composer-item-id={item.id}
        data-composer-item-kind={item.kind}
        data-skill-harness-group={item.harness}
        data-trigger-option-index={flatIndex}
        data-highlighted={isHighlighted ? "true" : undefined}
        className={cn(
          "flex w-full cursor-pointer items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs outline-none opacity-85",
          isHighlighted
            ? "bg-accent text-accent-foreground opacity-100"
            : "text-foreground hover:bg-accent/60 hover:opacity-100",
        )}
        onPointerDown={(event) => {
          event.preventDefault();
        }}
        onMouseDown={(event) => {
          event.preventDefault();
        }}
        onMouseMove={() => {
          if (!isHighlighted) {
            onHighlightIndex(flatIndex);
          }
        }}
        onClick={() => onSelect(item)}
      >
        <ItemIcon item={item} />
        <span className="truncate font-medium">{item.label}</span>
        <span className="shrink-0 text-xs text-muted-foreground">({item.count})</span>
        <ChevronIcon
          className="ms-auto size-3.5 shrink-0 text-muted-foreground"
          aria-hidden="true"
        />
      </button>
    );
  }
  const isSlashSkill = triggerKind === "slash-command" && item.kind === "skill";
  const isNestedWindow = item.kind === "window" && item.nested;
  const isOtherZoneSkill = item.kind === "skill" && item.zone === "other";
  const categoryKeys = {
    "@skill:": ["composer.groupSkills", "composer.categorySkillsDescription"],
    "@app:": ["composer.groupApps", "composer.categoryAppsDescription"],
    "@file:": ["botSidebar.libraryFiles", "composer.categoryFilesDescription"],
    "@thread:": ["nav.threads", "composer.categoryThreadsDescription"],
    "@tab:": ["composer.categoryTabs", "composer.categoryTabsDescription"],
  } as const;
  const itemLabel = item.kind === "category" ? t(categoryKeys[item.prefix][0]) : item.label;
  const secondaryText =
    item.kind === "category" ? t(categoryKeys[item.prefix][1]) :
    item.kind === "capability" ? t(
      item.capability === "browser"
        ? "composer.browserDescription"
        : item.capability === "phone"
          ? "composer.phoneDescription"
          : "composer.computerDescription",
    ) :
    item.description;
  const showDescription = Boolean(secondaryText && secondaryText !== itemLabel);
  return (
    <button
      id={optionId}
      type="button"
      role="option"
      aria-selected={isHighlighted}
      aria-setsize={setSize}
      aria-posinset={flatIndex + 1}
      data-composer-item-id={item.id}
      data-composer-item-kind={item.kind}
      aria-keyshortcuts={pin === null ? undefined : "Alt+P"}
      aria-description={pin === null ? undefined : t("composer.pinShortcut", { shortcut: "Alt+P" })}
      data-skill-zone={item.kind === "skill" ? item.zone : undefined}
      data-trigger-option-index={flatIndex}
      data-highlighted={isHighlighted ? "true" : undefined}
      data-window-nested={isNestedWindow ? "true" : undefined}
      data-composer-cua-notice={item.kind === "cua-notice" ? "true" : undefined}
      className={cn(
        "group/row flex w-full cursor-pointer items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-xs outline-none",
        isNestedWindow && "ps-6",
        isOtherZoneSkill && "opacity-80",
        isHighlighted
          ? "bg-accent text-accent-foreground"
          : "text-foreground hover:bg-accent/60",
      )}
      onPointerDown={(event) => {
        // Keep focus inside the TipTap editor so insertion works smoothly.
        event.preventDefault();
      }}
      onMouseDown={(event) => {
        // Retain editor focus on click in WebKit/Safari as well.
        event.preventDefault();
      }}
      onMouseMove={() => {
        if (!isHighlighted) {
          onHighlightIndex(flatIndex);
        }
      }}
      onClick={() => onSelect(item)}
    >
      <ItemIcon item={item} />
      <span
        className={cn(
          "min-w-0 truncate font-medium",
          item.kind === "skill" && showDescription
            ? "max-w-[45%] shrink-0"
            : "flex-1",
        )}
      >
        {isSlashSkill ? (
          <>
            <span className="text-muted-foreground">/skill:</span>
            {item.name}
          </>
        ) : (
          item.kind === "capability"
            ? t(
                item.capability === "browser"
                  ? "settings.skillsMcp.builtin.browser.label"
                  : item.capability === "phone"
                    ? "composer.phone"
                    : "composer.computer",
              )
            : item.kind === "cua-notice" ? t("composer.computerUnavailable") : itemLabel
        )}
      </span>
      {showDescription ? (
        <span
          className={cn(
            "min-w-0 truncate text-xs text-muted-foreground",
            item.kind === "skill" ? "flex-1" : "max-w-[55%]",
          )}
        >
          {secondaryText}
        </span>
      ) : null}
      {item.kind !== "skill" ? null : item.catalogSource ? (
        <SkillOrigin source={item.catalogSource} harnessId={item.harnessId} pluginName={item.pluginName} alsoIn={item.alsoIn} />
      ) : (
        <SkillSourceBadge kind={item.sourceKind} showSkillSuffix={triggerKind === "skill"} />
      )}
      {item.kind === "skill" && pin !== null ? (
        // For the pointer only: a listbox holds options and nothing else, so the keyboard and screen readers have Alt+P.
        <span
          aria-hidden="true"
          data-skill-pin={item.id}
          data-pin-state={pin}
          className={cn(
            "-my-1 -me-1 inline-flex size-6 shrink-0 items-center justify-center rounded-md",
            pin === "pinned" ? "text-foreground" : "text-muted-foreground opacity-0 group-hover/row:opacity-100 group-data-highlighted/row:opacity-100 pointer-coarse:opacity-100",
            pin === "full" ? "cursor-default" : "hover:bg-foreground/[0.08]",
          )}
          onClick={(event) => {
            event.stopPropagation();
            togglePinnedSkill(item);
          }}
        >
          <PinIcon className={cn("size-3.5", pin === "pinned" && "[&_path]:fill-current")} />
        </span>
      ) : null}
      {item.kind === "bot" && item.main ? (
        <span className="ms-auto shrink-0 text-xs text-muted-foreground" data-bot-role="main">
          {t("botSidebar.roleMain")}
        </span>
      ) : null}
      {item.kind === "app" && item.alwaysAllowed ? (
        <Badge
          className="ms-auto shrink-0"
          size="sm"
          variant="secondary"
          data-app-always-allowed="true"
        >
          {t("composer.alwaysAllowed")}
        </Badge>
      ) : null}
      {item.kind === "category" ? (
        <span className="ms-auto shrink-0 font-mono text-xs text-muted-foreground">
          {item.prefix}
        </span>
      ) : null}
      {item.kind === "cua-notice" ? (
        <Badge
          className="ms-auto shrink-0"
          size="sm"
          variant="secondary"
          data-cua-settings-link="true"
        >
          <SettingsIcon aria-hidden="true" className="text-current" />
          {t("nav.settings")}
        </Badge>
      ) : null}
    </button>
  );
});

/** Rows drawn when the menu opens (it shows about eight), and the rows added each time the list is scrolled near their end. */
const MENU_ROWS_STEP = 30;

export const ComposerTriggerMenu = memo(function ComposerTriggerMenu(
  props: ComposerTriggerMenuProps,
) {
  const {
    open,
    triggerKind,
    issueSearchAvailable = false,
    items,
    highlightedIndex,
    isLoading,
    emptyMessage,
    errorText,
    onRetrySearch,
    onHighlightIndex,
    onSelect,
    onDismiss,
    anchorElement,
  } = props;
  const t = useWebT();
  const menuId = useId();
  const pins = usePinnedSkills();
  const pinChange = useLastPinChange();
  // Only what was pinned since this menu opened is news.
  const [openedAt, setOpenedAt] = useState({ open, change: pinChange });
  if (openedAt.open !== open) setOpenedAt({ open, change: pinChange });
  const pinNews = open && pinChange !== null && pinChange !== openedAt.change ? pinChange : null;
  const listboxId = `${menuId}-listbox`;
  const retryOptionId = `${menuId}-retry`;
  const hasRetryAction = Boolean(errorText && onRetrySearch);
  const isRetryHighlighted = hasRetryAction && highlightedIndex === items.length;
  const activeOptionId =
    !open
      ? null
      : isRetryHighlighted
        ? retryOptionId
        : highlightedIndex >= 0 && highlightedIndex < items.length
          ? `${menuId}-opt-${highlightedIndex}`
          : null;

  const sentinelRef = useRef<HTMLSpanElement | null>(null);
  const popupRef = useRef<HTMLDivElement | null>(null);
  const [anchorRect, setAnchorRect] = useState<AnchorRect | null>(null);
  // A bare "$" can list hundreds of skills. The rows past the drawn ones follow when the list is scrolled or the highlight
  // jumps to them; the count is worked out in the render, so the highlighted row is there for the effects below.
  const [rowLimit, setRowLimit] = useState(MENU_ROWS_STEP);
  const neededRows = !open
    ? MENU_ROWS_STEP
    : highlightedIndex >= rowLimit && highlightedIndex < items.length
      ? highlightedIndex + MENU_ROWS_STEP
      : rowLimit;
  if (neededRows !== rowLimit) setRowLimit(neededRows);
  const highlightRow = useStableCallback(onHighlightIndex);
  const selectRow = useStableCallback(onSelect);

  // Measure [data-chat-composer-form="true"] anchor whenever menu opens or viewport changes.
  useLayoutEffect(() => {
    if (!open) return;
    const resolveAnchor = (): HTMLElement | null =>
      anchorElement ??
      sentinelRef.current?.closest<HTMLElement>('[data-chat-composer-form="true"]') ??
      sentinelRef.current?.parentElement ??
      null;

    const update = (event?: Event) => {
      // The list scrolling inside the menu moves nothing the menu is anchored to.
      if (event?.target instanceof Node && popupRef.current?.contains(event.target)) return;
      const next = computeAnchorRect(resolveAnchor());
      setAnchorRect((previous) =>
        previous && next && previous.left === next.left && previous.width === next.width && previous.bottom === next.bottom
          ? previous
          : next,
      );
    };
    update();
    window.addEventListener("resize", update);
    window.addEventListener("scroll", update, true);
    return () => {
      window.removeEventListener("resize", update);
      window.removeEventListener("scroll", update, true);
    };
  }, [open, anchorElement, items.length]);

  // Scroll active highlighted option into view and mirror aria-activedescendant/aria-controls on the composer editor.
  useLayoutEffect(() => {
    const anchor =
      anchorElement ??
      sentinelRef.current?.closest<HTMLElement>('[data-chat-composer-form="true"]') ??
      sentinelRef.current?.parentElement ??
      null;
    const editorEl =
      anchor?.querySelector<HTMLElement>('[data-goat2-composer-editor="true"]') ?? null;

    if (open && editorEl) {
      editorEl.setAttribute("aria-controls", listboxId);
      if (activeOptionId) {
        editorEl.setAttribute("aria-activedescendant", activeOptionId);
      } else {
        editorEl.removeAttribute("aria-activedescendant");
      }
    } else if (editorEl) {
      editorEl.removeAttribute("aria-activedescendant");
      if (editorEl.getAttribute("aria-controls") === listboxId) {
        editorEl.removeAttribute("aria-controls");
      }
    }

    if (open && highlightedIndex >= 0 && popupRef.current) {
      const selector = isRetryHighlighted
        ? '[data-testid="composer-search-retry-button"]'
        : `[data-trigger-option-index="${highlightedIndex}"]`;
      const el = popupRef.current.querySelector<HTMLElement>(selector);
      if (el && typeof el.scrollIntoView === "function") {
        el.scrollIntoView({ block: "nearest" });
      }
    }

    return () => {
      if (!editorEl) return;
      editorEl.removeAttribute("aria-activedescendant");
      if (editorEl.getAttribute("aria-controls") === listboxId) {
        editorEl.removeAttribute("aria-controls");
      }
    };
  }, [open, highlightedIndex, items, anchorElement, activeOptionId, isRetryHighlighted, listboxId]);

  // Dismiss cleanly when clicking outside the trigger popup & composer form.
  useWindowListener("pointerdown", (event) => {
    const popup = popupRef.current;
    const path = typeof event.composedPath === "function" ? event.composedPath() : [];
    if (
      popup &&
      (path.includes(popup) || (event.target instanceof Node && popup.contains(event.target)))
    ) {
      return;
    }
    if (
      event.target instanceof Element &&
      event.target.closest('[data-chat-composer-form="true"], [data-goat2-composer-editor="true"]')
    ) {
      return;
    }
    onDismiss();
  }, { capture: true, enabled: open });

  if (!open || typeof document === "undefined") {
    return <span ref={sentinelRef} aria-hidden="true" className="hidden" />;
  }

  // Below the last hook, so React Compiler caches it on items (.map in the JSX would otherwise stretch it across a hook).
  const groups = groupTriggerItems(items.slice(0, neededRows));

  const portalStyle: CSSProperties = anchorRect
    ? {
        position: "fixed",
        left: anchorRect.left,
        width: anchorRect.width,
        bottom: anchorRect.bottom,
        zIndex: 60,
      }
    : {
        position: "fixed",
        left: 16,
        right: 16,
        bottom: 84,
        maxWidth: 672,
        marginInline: "auto",
        zIndex: 60,
      };

  const searchingLabel = triggerKind === "pull-request" ? t("composer.pr.searching") : t("common.memorySearchSearching");
  const showListbox = items.length > 0 || !errorText;

  const menuBody = (
    <div
      ref={popupRef}
      style={portalStyle}
      data-composer-trigger-menu="true"
      data-composer-trigger-kind={triggerKind ?? ""}
      className="pointer-events-auto overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground"
    >
      {showListbox ? (
        <div
          id={listboxId}
          role="listbox"
          aria-label={menuAriaLabel(triggerKind, t, issueSearchAvailable)}
          className="max-h-64 overflow-y-auto p-1"
          onScroll={(event) => {
            const list = event.currentTarget;
            if (neededRows < items.length && list.scrollHeight - list.scrollTop - list.clientHeight < list.clientHeight) {
              setRowLimit(neededRows + MENU_ROWS_STEP);
            }
          }}
        >
          {items.length === 0 ? (
            isLoading ? (
              <div
                role="status"
                data-composer-trigger-empty="true"
                className="flex items-center gap-2 px-3 py-2.5 text-xs text-muted-foreground"
              >
                <Spinner size="sm" className="shrink-0" role={undefined} aria-label={undefined} aria-hidden="true" />
                <span>{searchingLabel}</span>
              </div>
            ) : emptyMessage === "" ? (
              <div
                aria-busy="true"
                data-composer-trigger-pending="true"
                className="min-h-8 px-3 py-2"
              />
            ) : (
              <div
                role="status"
                data-composer-trigger-empty="true"
                className="flex items-center gap-2 px-3 py-2.5 text-xs text-muted-foreground"
              >
                <span>{emptyMessage}</span>
              </div>
            )
          ) : (
            <>
            {groups.map((group, groupIndex) => {
              const groupLabel = localizedGroupLabel(group.category, t);
              return (
              <div
                key={group.category}
                role="group"
                aria-label={groupLabel}
                className={cn(
                  "mb-1 last:mb-0",
                  group.category === "Other harnesses" && groupIndex > 0 && "mt-1 border-t border-border/60 pt-1",
                )}
              >
                <div
                  data-composer-trigger-group={group.category}
                  className="px-2.5 pt-1.5 pb-1 text-xs font-medium tracking-wide text-muted-foreground uppercase"
                >
                  {groupLabel}
                </div>
                {group.entries.map(({ item, flatIndex }) => (
                  <TriggerMenuRow
                    key={item.id}
                    item={item}
                    flatIndex={flatIndex}
                    optionId={`${menuId}-opt-${flatIndex}`}
                    isHighlighted={flatIndex === highlightedIndex}
                    setSize={items.length}
                    triggerKind={triggerKind}
                    pin={item.kind !== "skill" ? null : pins.some((p) => p.id === item.id) ? "pinned" : pins.length < PINNED_SKILLS_MAX ? "free" : "full"}
                    onHighlightIndex={highlightRow}
                    onSelect={selectRow}
                  />
                ))}
              </div>
              );
            })}
            {isLoading && !errorText ? (
              <div
                role="status"
                className="flex items-center gap-1.5 border-t border-border/60 px-2.5 pt-1.5 pb-1 text-xs text-muted-foreground"
              >
                <Spinner size="xs" className="shrink-0" role={undefined} aria-label={undefined} aria-hidden="true" />
                <span>{triggerKind === "pull-request" ? t("composer.pr.searching") : t("pulls.loadingMore")}</span>
              </div>
            ) : null}
          </>
        )}
        </div>
      ) : null}
      <div aria-live="polite" data-skill-pin-status="" className={pinNews?.result === "full" ? "border-t border-border/60 px-3 py-2 text-xs text-muted-foreground" : "sr-only"}>
        {pinNews === null ? null
          : pinNews.result === "full" ? t("composer.pinFull", { count: PINNED_SKILLS_MAX })
          : t(pinNews.result === "pinned" ? "composer.skillPinned" : "composer.skillUnpinned", { name: pinNews.label })}
      </div>
      {errorText ? (
        <div
          id={showListbox ? undefined : listboxId}
          data-composer-search-error="true"
          data-composer-thread-search-error="true"
          className={cn(
            "flex items-center justify-between gap-2 px-3 py-2 text-xs leading-4 text-muted-foreground",
            items.length > 0 && "border-t border-border/60",
          )}
        >
          <span role="status" className="min-w-0 truncate">{localizeHostError(errorText)}</span>
          {onRetrySearch ? (
            <button
              id={retryOptionId}
              type="button"
              data-testid="composer-search-retry-button"
              data-highlighted={isRetryHighlighted ? "true" : undefined}
              aria-disabled={isLoading ? "true" : undefined}
              className={cn(
                "inline-flex min-h-6 shrink-0 cursor-pointer items-center rounded-[calc(var(--radius-mark)+1px)] bg-foreground/[0.06] px-2.5 text-xs font-medium text-foreground hover:bg-accent hover:text-accent-foreground focus-visible:outline-1 focus-visible:outline-ring aria-disabled:cursor-default aria-disabled:opacity-60",
                isRetryHighlighted && "bg-accent text-accent-foreground ring-1 ring-ring",
              )}
              onPointerDown={(event) => {
                event.preventDefault();
              }}
              onMouseDown={(event) => {
                event.preventDefault();
              }}
              onClick={() => {
                if (isLoading) return;
                onHighlightIndex(-1);
                onRetrySearch();
              }}
            >
              {isLoading ? t("search.retrying") : t("search.retry")}
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );

  return (
    <>
      <span ref={sentinelRef} aria-hidden="true" className="hidden" />
      {createPortal(menuBody, v1PortalRoot())}
    </>
  );
});
