import "../i18n/groups/providers.ts";
import { localizeHostError } from "../i18n/hostErrors";
// Floating composer trigger popover (@ / # / $ / /, W5-S2 + Web-S3).
// Portaled into the [data-v1][data-v1-portal] root (matching v1-lift.py portal convention) and anchored
// cleanly above [data-chat-composer-form="true"].
// Adapted from GOAT v1 apps/web/src/components/chat/ComposerCommandMenu.tsx (@916b5ccc1b2, MIT; docs/PROVENANCE.md).
import { memo, useId, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { createPortal } from "react-dom";
import { useWindowListener } from "../hooks/useGlobalListener.ts";
import {
  BrowserUseIcon,
  ComputerUseIcon,
  PhoneUseIcon,
} from "../components/icons/SurfaceUseIcons.tsx";
import {
  BlocksIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  CodeIcon,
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
import {
  SKILL_SOURCE_LABELS,
  type SkillSourceKind,
} from "./composerCatalogTypes.ts";
import { v1PortalRoot } from "../popup/base-ui/portalRoot.ts";
import { useWebT } from "../i18n/index.ts";
import { buildNativeAppIconRef, NativeAppLogo } from "../assets/NativeAppLogo.tsx";
import type { ComposerTriggerKind } from "./composerTriggerEngine.ts";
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

const CATALOG_SKILL_ICON_BY_SOURCE: Record<SkillSourceKind, IconComponent> = {
  workspace: FolderIcon,
  goat: StarIcon,
  antigravity: LayersIcon,
  codex: CodeIcon,
  claude: TerminalIcon,
  agents: LayersIcon,
  builtIn: SlidersHorizontalIcon,
};

function skillSourceLabel(source: SkillSourceKind, t: ReturnType<typeof useWebT>): string {
  if (source === "workspace") return t("details.workspace");
  if (source === "agents") return t("settings.group.agents");
  if (source === "builtIn") return t("composer.sourceBuiltIn");
  return SKILL_SOURCE_LABELS[source];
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
    "Issues": "pullRequestPanel.issues", "Pull requests": "composer.pr.groupHeader", "Skills": "composer.groupSkills", "Commands": "composer.groupCommands",
    "Global & Workspace": "composer.groupGlobalWorkspace", "Built-in": "composer.groupBuiltIn",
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
      const SkillIcon = item.catalogSource
        ? CATALOG_SKILL_ICON_BY_SOURCE[item.catalogSource]
        : SKILL_SOURCE_ICON_BY_KIND[item.sourceKind];
      return <SkillIcon className={iconClass} aria-hidden="true" />;
    }
    case "skill-harness-group": {
      const HarnessIcon = CATALOG_SKILL_ICON_BY_SOURCE[item.harness];
      return <HarnessIcon className={iconClass} aria-hidden="true" />;
    }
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

function SkillSourceBadge(props: {
  readonly kind: ProviderSkillSourceKind;
  readonly catalogSource?: SkillSourceKind | undefined;
  readonly showSkillSuffix: boolean;
}) {
  const t = useWebT();
  if (props.catalogSource) {
    const Icon = CATALOG_SKILL_ICON_BY_SOURCE[props.catalogSource];
    return (
      <Badge
        className="ms-auto shrink-0"
        size="sm"
        variant="secondary"
        data-skill-source-badge={props.catalogSource}
      >
        <Icon aria-hidden="true" className="text-current" />
        {skillSourceLabel(props.catalogSource, t)}
      </Badge>
    );
  }
  const Icon = SKILL_SOURCE_ICON_BY_KIND[props.kind];
  const sourceKeys = { builtin: "composer.sourceBuiltIn", app: "fleetUpdates.dialog.badgeApp", repo: "composer.sourceRepo", project: "settings.projects.projectLabel", personal: "composer.sourcePersonal", system: "composer.sourceSystem", other: "settings.secrets.scopes.provider" } as const;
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

  // Measure [data-chat-composer-form="true"] anchor whenever menu opens or viewport changes.
  useLayoutEffect(() => {
    if (!open) return;
    const resolveAnchor = (): HTMLElement | null =>
      anchorElement ??
      sentinelRef.current?.closest<HTMLElement>('[data-chat-composer-form="true"]') ??
      sentinelRef.current?.parentElement ??
      null;

    const update = () => {
      setAnchorRect(computeAnchorRect(resolveAnchor()));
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
  const groups = groupTriggerItems(items);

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

  const searchingLabel = triggerKind === "pull-request" ? t("composer.pr.searching") : t("settings.memory.search.searching");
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
                {group.entries.map(({ item, flatIndex }) => {
                  const isHighlighted = flatIndex === highlightedIndex;
                  const optionId = `${menuId}-opt-${flatIndex}`;
                  if (item.kind === "skill-harness-group") {
                    const ChevronIcon = item.expanded ? ChevronDownIcon : ChevronRightIcon;
                    return (
                      <button
                        key={item.id}
                        id={optionId}
                        type="button"
                        role="option"
                        aria-selected={isHighlighted}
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
                          if (highlightedIndex !== flatIndex) {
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
                  const shadowedHint =
                    item.kind === "skill" && item.shadowed && item.shadowed.length > 0
                      ? t("composer.alsoIn", { sources: item.shadowed.map((s) => skillSourceLabel(s, t)).join(", ") })
                      : "";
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
                    item.kind === "skill" && shadowedHint
                      ? item.description
                        ? `${item.description} · ${shadowedHint}`
                        : shadowedHint
                      : item.description;
                  const showDescription = Boolean(secondaryText && secondaryText !== itemLabel);
                  return (
                    <button
                      key={item.id}
                      id={optionId}
                      type="button"
                      role="option"
                      aria-selected={isHighlighted}
                      data-composer-item-id={item.id}
                      data-composer-item-kind={item.kind}
                      data-skill-zone={item.kind === "skill" ? item.zone : undefined}
                      data-trigger-option-index={flatIndex}
                      data-highlighted={isHighlighted ? "true" : undefined}
                      data-window-nested={isNestedWindow ? "true" : undefined}
                      data-composer-cua-notice={item.kind === "cua-notice" ? "true" : undefined}
                      className={cn(
                        "flex w-full cursor-pointer items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-xs outline-none",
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
                        if (highlightedIndex !== flatIndex) {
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
                      {item.kind === "skill" ? (
                        <SkillSourceBadge
                          kind={item.sourceKind}
                          catalogSource={item.catalogSource}
                          showSkillSuffix={triggerKind === "skill"}
                        />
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
                })}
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
