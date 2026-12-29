// 5-group · 15-page Settings sidebar + universal `← Back to [prev] (Esc)` (IA-RULE-03/04).
// Uses unified 1.75px monochrome SVG glyphs, bilingual `/` & `⌘K` search, and calm consumer-desktop rhythm.
import { useEffect, useRef, useState, type ComponentType, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import { useWindowListener } from "../hooks/useGlobalListener.ts";
import { setV1Location } from "../surfaces.ts";
import { scrollToSettingsTarget } from "../surfaces.settings.ts";
import { XIcon } from "../solarEntry.ts";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import { StatusPill } from "./projects/styles.tsx";
import "./settingsChrome.css";
import {
  SETTINGS_ACCOUNT_PATH,
  SETTINGS_APPEARANCE_PATH,
  SETTINGS_BOTS_CHANNELS_PATH,
  SETTINGS_BROWSER_PATH,
  SETTINGS_COMPUTER_USE_PATH,
  SETTINGS_DEVICES_PATH,
  SETTINGS_FLEET_PATH,
  SETTINGS_GENERAL_PATH,
  SETTINGS_MACHINES_PATH,
  SETTINGS_MEMORY_STORAGE_PATH,
  SETTINGS_PROJECTS_GIT_PATH,
  SETTINGS_PROVIDERS_PATH,
  SETTINGS_SECRETS_PATH,
  SETTINGS_SECURITY_SYSTEM_PATH,
  SETTINGS_SKILLS_MCP_PATH,
  certTrustSettingsAvailable,
  isMacSettingsPlatform,
  resolveSettingsRoute,
  withPreservedScope,
} from "./SettingsMode.tsx";
import { permissionsAvailable } from "./PermissionsPage.tsx";
import { isSettingsSearchEntryVisible, normalizeSettingsQuery, rankSettingsEntry, SETTINGS_SEARCH_ENTRIES, type SettingsSearchEntry, type SettingsSearchVisibility } from "./settingsSearch.ts";
import { EXTRA_SETTINGS_SEARCH_ENTRIES } from "./settingsSearchExtra.ts";
import {
  SettingsAccountSvg,
  SettingsAppearanceSvg,
  SettingsArrowLeftSvg,
  SettingsBotsChannelsSvg,
  SettingsBrowserSvg,
  SettingsComputerUseSvg,
  SettingsDevicesSvg,
  SettingsFleetSvg,
  SettingsMachinesSvg,
  SettingsMemoryStorageSvg,
  SettingsProjectsGitSvg,
  SettingsProvidersSvg,
  SettingsSecuritySystemSvg,
  SettingsSkillsMcpSvg,
  SettingsSlidersSvg,
  SettingsVaultSvg,
} from "./settingsNavIcons.tsx";
import { escapeOwnedAbove } from "../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { confirmWithDialogFallback, isConfirmDialogActive } from "../confirmDialog.ts";
import { useWebLocale, useWebT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import { usePerceivedPerfPrewarmList } from "../hooks/usePerceivedPerfPrewarm.ts";

export interface SettingsSection {
  readonly path: string;
  readonly label: string;
  readonly labelKey?: WebTranslationKey;
  readonly icon: ComponentType<{ size?: number }>;
  readonly live: boolean;
}

export interface SettingsGroup {
  readonly label: string;
  readonly labelKey?: WebTranslationKey;
  readonly sections: ReadonlyArray<SettingsSection>;
}

export function settingsSectionDisplayLabel(
  item: { readonly label: string; readonly labelKey?: WebTranslationKey },
  _locale: WebLocale,
  translate: (key: WebTranslationKey) => string,
): string {
  return item.labelKey ? translate(item.labelKey) : item.label;
}

/** 5 groups · 15 canonical pages (App, Agents, Controls, Workspace, System). */
export const SETTINGS_GROUPS: ReadonlyArray<SettingsGroup> = [
  {
    label: "App",
    labelKey: "settings.group.app",
    sections: [
      { path: SETTINGS_GENERAL_PATH, label: "General", labelKey: "settings.section.general", icon: SettingsSlidersSvg, live: true },
      { path: SETTINGS_APPEARANCE_PATH, label: "Appearance", labelKey: "settings.section.appearance", icon: SettingsAppearanceSvg, live: true },
      { path: SETTINGS_ACCOUNT_PATH, label: "Account", labelKey: "settings.section.account", icon: SettingsAccountSvg, live: true },
    ],
  },
  {
    label: "Agents",
    labelKey: "settings.group.agents",
    sections: [
      { path: SETTINGS_PROVIDERS_PATH, label: "Providers", labelKey: "settings.section.providers", icon: SettingsProvidersSvg, live: true },
      { path: SETTINGS_BOTS_CHANNELS_PATH, label: "Bots & Channels", labelKey: "settings.section.botsChannels", icon: SettingsBotsChannelsSvg, live: true },
      { path: SETTINGS_SKILLS_MCP_PATH, label: "Skills & MCP", labelKey: "settings.section.skillsMcp", icon: SettingsSkillsMcpSvg, live: true },
    ],
  },
  {
    label: "Controls",
    labelKey: "settings.group.controls",
    sections: [
      { path: SETTINGS_COMPUTER_USE_PATH, label: "Computer use", labelKey: "settings.section.computerUse", icon: SettingsComputerUseSvg, live: true },
      { path: SETTINGS_BROWSER_PATH, label: "Browser", labelKey: "settings.section.browser", icon: SettingsBrowserSvg, live: true },
      { path: SETTINGS_DEVICES_PATH, label: "Phone & Devices", labelKey: "settings.section.phoneDevices", icon: SettingsDevicesSvg, live: true },
      { path: SETTINGS_SECRETS_PATH, label: "Vault & Secrets", labelKey: "settings.section.vaultSecrets", icon: SettingsVaultSvg, live: true },
    ],
  },
  {
    label: "Workspace",
    labelKey: "settings.group.workspace",
    sections: [
      { path: SETTINGS_PROJECTS_GIT_PATH, label: "Projects & Git", labelKey: "settings.section.projectsGit", icon: SettingsProjectsGitSvg, live: true },
      { path: SETTINGS_MEMORY_STORAGE_PATH, label: "Memory & Storage", labelKey: "settings.section.memoryStorage", icon: SettingsMemoryStorageSvg, live: true },
    ],
  },
  {
    label: "System",
    labelKey: "settings.group.system",
    sections: [
      { path: SETTINGS_FLEET_PATH, label: "Fleet", labelKey: "settings.section.fleet", icon: SettingsFleetSvg, live: true },
      { path: SETTINGS_MACHINES_PATH, label: "Machines", labelKey: "settings.section.machines", icon: SettingsMachinesSvg, live: true },
      { path: SETTINGS_SECURITY_SYSTEM_PATH, label: "Security & System", labelKey: "settings.section.securitySystem", icon: SettingsSecuritySystemSvg, live: true },
    ],
  },
];

export function settingsSection(path: string): SettingsSection | null {
  const direct = SETTINGS_GROUPS.flatMap((g) => g.sections).find((s) => s.path === path);
  if (direct) return direct;
  const resolved = resolveSettingsRoute(path);
  if (resolved.kind === "redirect-mode") {
    return null;
  }
  return SETTINGS_GROUPS.flatMap((g) => g.sections).find((s) => s.path === resolved.canonicalPath) ?? null;
}

const UNIFIED_NAV_SEARCH_ITEMS: ReadonlyArray<SettingsSearchEntry> = [
  ...SETTINGS_SEARCH_ENTRIES,
  ...EXTRA_SETTINGS_SEARCH_ENTRIES,
];

const TYPOGRAPHY_ADVANCED_KEY = "goat:typography-advanced";
const RESULTS_LISTBOX_ID = "settings-nav-search-results";

function isAdvancedTypographyTargetId(targetId: string): boolean {
  if (targetId === "prompt-font" || targetId === "terminal-font") return true;
  return targetId === "font-smoothing" && isMacSettingsPlatform();
}

function revealTargetBeforeScroll(targetId: string): void {
  if (!isAdvancedTypographyTargetId(targetId) || typeof window === "undefined") return;
  try {
    window.localStorage.setItem(TYPOGRAPHY_ADVANCED_KEY, "true");
  } catch {
    // Ignore storage failures when expanding advanced typography.
  }
}

export function searchSettingsNav(
  query: string,
  currentSearch?: Readonly<Record<string, string>>,
): ReadonlyArray<SettingsSearchEntry> {
  const normalized = normalizeSettingsQuery(query);
  if (normalized.length === 0) return [];
  const tokens = normalized.split(" ");
  const visibility: SettingsSearchVisibility = {
    isMac: isMacSettingsPlatform(),
    osPermissions: permissionsAvailable(),
    // Certificates belong to this computer, so the card is not there while Settings shows another machine.
    certTrust: certTrustSettingsAvailable() && !currentSearch?.scopeMachine,
  };
  const ranked: Array<{ readonly item: SettingsSearchEntry; readonly score: number; readonly index: number }> = [];

  for (let index = 0; index < UNIFIED_NAV_SEARCH_ITEMS.length; index += 1) {
    const item = UNIFIED_NAV_SEARCH_ITEMS[index];
    if (!item) continue;
    if (!isSettingsSearchEntryVisible(item, visibility)) continue;
    const score = rankSettingsEntry(item, normalized, tokens);
    if (score >= 0) ranked.push({ item, score, index });
  }

  ranked.sort((left, right) => right.score - left.score || left.index - right.index);
  return ranked.map((entry) => entry.item);
}

let pendingScrollFrame: number | null = null;

function scheduleTargetScroll(targetId: string, samePage: boolean): void {
  if (typeof window === "undefined") return;
  if (pendingScrollFrame !== null) {
    window.cancelAnimationFrame(pendingScrollFrame);
    pendingScrollFrame = null;
  }
  if (samePage && scrollToSettingsTarget(targetId, { highlight: true })) return;
  let attemptsLeft = 60;
  const tick = () => {
    pendingScrollFrame = null;
    if (scrollToSettingsTarget(targetId, { highlight: true })) return;
    attemptsLeft -= 1;
    if (attemptsLeft > 0) {
      pendingScrollFrame = window.requestAnimationFrame(tick);
    }
  };
  pendingScrollFrame = window.requestAnimationFrame(tick);
}

function highlightSearchMatch(label: string, rawQuery: string): ReactNode {
  const trimmed = rawQuery.trim();
  if (!trimmed) return label;
  const tokens = trimmed.split(/\s+/).filter((token) => token.length > 0);
  if (tokens.length === 0) return label;
  const lower = label.toLowerCase();
  let matchStart = -1;
  let matchLength = 0;
  for (const token of tokens) {
    const idx = lower.indexOf(token.toLowerCase());
    if (idx !== -1 && (matchStart === -1 || idx < matchStart)) {
      matchStart = idx;
      matchLength = token.length;
    }
  }
  if (matchStart === -1 || matchLength === 0) return label;
  return (
    <>
      {label.slice(0, matchStart)}
      <mark data-settings-search-mark="">{label.slice(matchStart, matchStart + matchLength)}</mark>
      {label.slice(matchStart + matchLength)}
    </>
  );
}

function sectionIconForPath(targetPath: string): ComponentType<{ size?: number }> {
  return settingsSection(targetPath)?.icon ?? SettingsSlidersSvg;
}

function hasUnsavedSettingsDraft(): boolean {
  if (typeof document === "undefined") return false;
  for (const node of document.querySelectorAll('[data-settings-unsaved-draft="true"]')) {
    if (node.closest("[hidden], [inert]") === null) return true;
  }
  return false;
}

export interface SettingsNavReturnProps {
  /** Human-readable name of the previous workspace/bot (e.g., "Threads", "Reviewer", "Fleet"). */
  readonly label: string;
  /** Optional botId or mode marker for accessibility & tests. */
  readonly targetId?: string | undefined;
  readonly onReturn: () => void;
  readonly onDismiss?: (() => void) | undefined;
}

export function SettingsNav({
  path,
  onOpen,
  onPrewarmSection,
  returnControl,
  memoryReviewPending = false,
  currentSearch,
}: {
  readonly path: string;
  readonly onOpen: (path: string, hash?: string) => void;
  readonly onPrewarmSection?: ((path: string) => void) | undefined;
  readonly returnControl?: SettingsNavReturnProps | null | undefined;
  readonly memoryReviewPending?: boolean;
  readonly currentSearch?: Readonly<Record<string, string>> | undefined;
}) {
  const locale = useWebLocale();
  const webT = useWebT();
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const returnRef = useLatestRef(returnControl);
  const sectionPrewarm = usePerceivedPerfPrewarmList("settings-section", onPrewarmSection);

  const resolvedActive = resolveSettingsRoute(path);
  const canonicalActivePath = resolvedActive.kind === "settings" ? resolvedActive.canonicalPath : path;

  // "/" or Cmd/Ctrl+K focuses settings search; "Escape" returns to the previous workspace when not editing or inside a modal.
  useWindowListener("keydown", (e) => {
    if (e.defaultPrevented || isImeComposingEvent(e)) return;
    const target = e.target;
    if (target instanceof Element && target.closest("[data-keybinding-capture]") !== null) return;
    const inEditable =
      target instanceof Element &&
      Boolean(target.closest("input, textarea, select, [contenteditable=true]"));
    const hasOpenOverlay =
      escapeOwnedAbove(target) ||
      Boolean(document.querySelector('[data-sidebar-overlay="true"]'));
    const escapeOwnedBySettingsBanner =
      target instanceof Element && target.closest('[data-settings-escape-owner="true"]') !== null;
    if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "k" && !hasOpenOverlay) {
      e.preventDefault();
      e.stopPropagation();
      input.current?.focus();
      input.current?.select();
      return;
    }
    if (e.key === "/" && !e.metaKey && !e.ctrlKey && !e.altKey && !inEditable && !hasOpenOverlay) {
      e.preventDefault();
      input.current?.focus();
      return;
    }
    if (
      e.key === "Escape" &&
      !e.metaKey &&
      !e.ctrlKey &&
      !e.altKey &&
      !e.shiftKey &&
      !inEditable &&
      !hasOpenOverlay &&
      !escapeOwnedBySettingsBanner &&
      !isConfirmDialogActive() &&
      returnRef.current
    ) {
      e.preventDefault();
      if (hasUnsavedSettingsDraft()) {
        const leave = returnRef.current.onReturn;
        void confirmWithDialogFallback(webT("settings.nav.unsavedEscapeConfirm"), {
          variant: "destructive",
          labels: {
            confirm: webT("settings.nav.unsavedEscapeLeave"),
            cancel: webT("settings.nav.unsavedEscapeStay"),
          },
          initialFocus: "cancel",
        }).then((confirmed) => {
          if (confirmed) leave();
        });
        return;
      }
      returnRef.current.onReturn();
    }
  }, { capture: true });

  const isSearching = query.trim().length > 0;
  const results = isSearching ? searchSettingsNav(query, currentSearch) : [];
  const clampedActiveIndex =
    results.length === 0 ? -1 : Math.min(Math.max(activeIndex, 0), results.length - 1);
  const activeResult = clampedActiveIndex >= 0 ? results[clampedActiveIndex] : undefined;

  const groups = SETTINGS_GROUPS.map((g) => ({
    ...g,
    displayLabel: settingsSectionDisplayLabel(g, locale, webT),
    sections: g.sections.map((s) => ({
      ...s,
      displayLabel: settingsSectionDisplayLabel(s, locale, webT),
    })),
  }));

  const clearSearch = () => {
    setQuery("");
    setActiveIndex(0);
  };

  const openSearchResult = (item: SettingsSearchEntry) => {
    clearSearch();
    const preserved = withPreservedScope(currentSearch);
    const resolved = resolveSettingsRoute(item.path, preserved, item.targetId ? `#${item.targetId}` : undefined);
    const samePage = resolved.kind === "settings" && resolved.canonicalPath === canonicalActivePath;
    if (item.targetId) {
      revealTargetBeforeScroll(item.targetId);
    }
    onOpen(item.path, item.targetId ? `#${item.targetId}` : undefined);
    if (item.targetId && resolved.kind === "settings") {
      setV1Location({ pathname: resolved.canonicalPath, hash: `#${item.targetId}`, search: withPreservedScope(currentSearch, resolved.search) });
      scheduleTargetScroll(item.targetId, samePage);
    }
  };

  const handleSearchKeyDown = (e: ReactKeyboardEvent<HTMLInputElement>) => {
    if (isImeComposingEvent(e)) return;
    if (e.key === "Escape") {
      e.preventDefault();
      clearSearch();
      input.current?.blur();
      return;
    }
    if (!isSearching || results.length === 0) return;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      const base = clampedActiveIndex >= 0 ? clampedActiveIndex : 0;
      setActiveIndex((base + 1) % results.length);
      return;
    }
    if (e.key === "ArrowUp") {
      e.preventDefault();
      const base = clampedActiveIndex >= 0 ? clampedActiveIndex : 0;
      setActiveIndex((base - 1 + results.length) % results.length);
      return;
    }
    if (e.key === "Enter") {
      const target = activeResult ?? results[0];
      if (!target) return;
      e.preventDefault();
      openSearchResult(target);
    }
  };

  const activeOptionRef = useRef<HTMLButtonElement | null>(null);
  const quickTopics: ReadonlyArray<{ readonly label: string; readonly query: string }> = [
    { label: webT("settings.nav.quickTopicComputer"), query: webT("settings.nav.quickTopicComputer") },
    { label: webT("settings.nav.quickTopicBrowser"), query: webT("settings.nav.quickTopicBrowser") },
    { label: webT("settings.nav.quickTopicPhone"), query: webT("settings.nav.quickTopicPhone") },
    { label: webT("settings.nav.quickTopicVault"), query: webT("settings.nav.quickTopicVault") },
  ];

  // Keep the keyboard-selected search result visible while stepping with ArrowUp / ArrowDown.
  // oxlint-disable-next-line goat/react-effect-budget -- keeps keyboard-highlighted listbox option scrolled into view
  useEffect(() => {
    if (!isSearching) return;
    activeOptionRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [isSearching, activeResult?.id]);

  return (
    <nav
      aria-label={webT("settings.nav.ariaLabel")}
      data-settings-nav=""
      style={{
        alignSelf: "stretch",
        backgroundColor: "var(--surface-sidebar)",
        boxSizing: "border-box",
        display: "flex",
        flexDirection: "column",
        flexShrink: 0,
        gap: 6,
        paddingBottom: 8,
        paddingInline: 8,
        paddingTop: 8,
        width: 236,
        minHeight: 0,
        overflow: "auto",
      }}
    >
      {returnControl ? (
        <div
          role="navigation"
          aria-label={webT("settings.nav.backTo", { target: returnControl.label })}
          data-settings-return=""
          {...(returnControl.targetId ? { "data-return-banner": returnControl.targetId } : {})}
          style={{ display: "flex", alignItems: "center", gap: 4, flexShrink: 0 }}
        >
          <button
            type="button"
            data-return-banner-back=""
            aria-label={webT("settings.nav.backToAria", { target: returnControl.label })}
            onClick={returnControl.onReturn}
            style={{
              all: "unset",
              boxSizing: "border-box",
              alignItems: "center",
              backgroundColor: "var(--surface-bevel-inner, var(--goat2-surface, #FFFFFF))",
              border: "1px solid var(--border-bevel-inner, var(--goat2-border-strong, #DADADA))",
              borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
              boxShadow: "inset 0 1px 0 var(--bevel-highlight, rgba(255,255,255,0.75)), 0 1px 2px var(--bevel-contact-shadow, rgba(0,0,0,0.04))",
              color: INK,
              cursor: "pointer",
              display: "flex",
              flex: 1,
              gap: 7,
              height: 30,
              minWidth: 0,
              paddingInline: 8,
            }}
          >
            <SettingsArrowLeftSvg size={13} />
            <span
              style={{
                flex: 1,
                minWidth: 0,
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
                ...text(12, INK, 500),
              }}
            >
              {webT("settings.nav.backTo", { target: returnControl.label })}
            </span>
            <span
              aria-hidden="true"
              style={{
                border: "1px solid var(--border-subtle, var(--goat2-border-strong, #DADADA))",
                borderRadius: "max(1px, calc(var(--radius-mark) - 2px))",
                flexShrink: 0,
                paddingBlock: 1,
                paddingInline: 4,
                ...text(12, FAINT),
                lineHeight: "14px",
              }}
            >
              {webT("settings.nav.escKey")}
            </span>
          </button>
          {returnControl.onDismiss ? (
            <button
              type="button"
              data-return-banner-dismiss=""
              aria-label={webT("botSidebar.returnDismiss")}
              onClick={returnControl.onDismiss}
              style={{
                alignItems: "center",
                borderRadius: "var(--radius-mark)",
                cursor: "pointer",
                display: "inline-flex",
                flexShrink: 0,
                height: 26,
                justifyContent: "center",
                width: 22,
              }}
            >
              <XIcon size={12} />
            </button>
          ) : null}
        </div>
      ) : null}

      <label
        data-settings-search-box=""
        style={{
          alignItems: "center",
          backgroundColor: "var(--surface-code-well, var(--goat2-input-bg, #EDEDED))",
          border: "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
          borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
          boxSizing: "border-box",
          display: "flex",
          flexShrink: 0,
          gap: 8,
          height: 32,
          paddingInline: 9,
        }}
      >
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
          <circle cx="11" cy="11" r="7" fill="none" stroke={FAINT} strokeWidth="1.75" />
          <path d="m20 20-3.5-3.5" stroke={FAINT} strokeWidth="1.75" strokeLinecap="round" />
        </svg>
        <input
          ref={input}
          role="combobox"
          aria-label={webT("settings.nav.searchPlaceholder")}
          aria-autocomplete="list"
          aria-expanded={isSearching && results.length > 0}
          aria-controls={isSearching && results.length > 0 ? RESULTS_LISTBOX_ID : undefined}
          aria-activedescendant={activeResult ? `settings-nav-search-result-${activeResult.id}` : undefined}
          placeholder={webT("settings.nav.searchPlaceholder")}
          value={query}
          onChange={(e) => {
            setQuery(e.target.value);
            setActiveIndex(0);
          }}
          onKeyDown={handleSearchKeyDown}
          style={{ all: "unset", flex: 1, minWidth: 0, fontFamily: "var(--font-sans, system-ui, sans-serif)", fontSize: 13, lineHeight: "16px", color: INK }}
        />
        {isSearching ? (
          <button
            type="button"
            data-settings-search-clear=""
            aria-label={webT("settings.nav.clearSearchAria")}
            onClick={() => {
              clearSearch();
              input.current?.focus();
            }}
            style={{ alignItems: "center", borderRadius: "max(1px, calc(var(--radius-mark) - 2px))", cursor: "pointer", display: "inline-flex", height: 18, justifyContent: "center", width: 18 }}
          >
            <XIcon size={12} />
          </button>
        ) : (
          <span aria-hidden="true" style={{ border: "1px solid var(--border-subtle, var(--goat2-border-strong, #DADADA))", borderRadius: "max(1px, calc(var(--radius-mark) - 2px))", paddingBlock: 1, paddingInline: 5, ...text(12, FAINT), lineHeight: "14px" }}>/</span>
        )}
      </label>

      {isSearching ? (
        results.length === 0 ? (
          <div style={{ display: "flex", flexDirection: "column", gap: 10, padding: "12px 6px" }}>
            <div role="status" style={{ ...text(12, MUTED) }}>
              {webT("settings.nav.noMatches")}
            </div>
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <span style={{ ...text(12, FAINT, 500) }}>{webT("settings.nav.quickTopics")}</span>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                {quickTopics.map((topic) => (
                  <button
                    key={topic.label}
                    type="button"
                    data-settings-quick-chip=""
                    onClick={() => {
                      setQuery(topic.query);
                      setActiveIndex(0);
                      input.current?.focus();
                    }}
                    style={{
                      all: "unset",
                      boxSizing: "border-box",
                      backgroundColor: "var(--surface-well, var(--goat2-surface, #FFFFFF))",
                      border: "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
                      borderRadius: "var(--radius-control)",
                      cursor: "pointer",
                      padding: "3px 9px",
                      ...text(12, INK, 500),
                    }}
                  >
                    {topic.label}
                  </button>
                ))}
              </div>
            </div>
          </div>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 4, paddingTop: 2 }}>
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                paddingInline: 8,
                paddingBlock: 2,
                ...text(12, FAINT, 500),
                fontVariantNumeric: "tabular-nums",
              }}
            >
              <span>{webT("settings.nav.resultsCount", { count: results.length })}</span>
              <span aria-hidden="true">↑↓ ↵</span>
            </div>
            <div
              id={RESULTS_LISTBOX_ID}
              role="listbox"
              aria-label={webT("settings.nav.resultsAria")}
              style={{ display: "flex", flexDirection: "column", gap: 2 }}
            >
              {results.map((item, index) => {
                const active = index === clampedActiveIndex;
                const Icon = sectionIconForPath(item.path);
                const subtitle =
                  item.title === item.pageLabel
                    ? item.section
                    : item.section !== item.pageLabel
                      ? `${item.pageLabel} · ${item.section}`
                      : item.pageLabel;
                return (
                  <button
                    key={item.id}
                    ref={active ? activeOptionRef : undefined}
                    id={`settings-nav-search-result-${item.id}`}
                    type="button"
                    role="option"
                    aria-selected={active}
                    data-settings-search-result={item.id}
                    tabIndex={-1}
                    {...sectionPrewarm.propsFor(item.path, item.path !== canonicalActivePath)}
                    onClick={() => openSearchResult(item)}
                    style={{
                      all: "unset",
                      boxSizing: "border-box",
                      alignItems: "flex-start",
                      borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                      cursor: "pointer",
                      display: "flex",
                      flexShrink: 0,
                      gap: 9,
                      padding: "7px 8px",
                      color: active ? INK : MUTED,
                      ...(active ? { backgroundColor: "var(--surface-row-selected, var(--goat2-row-selected, #EAEAEA))" } : {}),
                    }}
                  >
                    <span style={{ alignItems: "center", display: "inline-flex", flexShrink: 0, paddingTop: 2 }}>
                      <Icon size={15} />
                    </span>
                    <span style={{ display: "flex", flex: 1, flexDirection: "column", gap: 2, minWidth: 0, textAlign: "left" }}>
                      <span style={{ fontFamily: "var(--font-sans, system-ui, sans-serif)", fontSize: 13, fontWeight: 500, lineHeight: "16px", color: INK, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                        {highlightSearchMatch(item.title, query)}
                      </span>
                      <span style={{ ...text(12, active ? MUTED : FAINT), lineHeight: "15px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                        {subtitle}
                      </span>
                      {item.description ? (
                        <span style={{ ...text(12, MUTED), lineHeight: "15px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                          {item.description}
                        </span>
                      ) : null}
                    </span>
                  </button>
                );
              })}
            </div>
          </div>
        )
      ) : (
        <div {...sectionPrewarm.containerProps} style={{ display: "flex", flexDirection: "column", gap: 1 }}>
          {groups.map((g, groupIndex) => (
            <div key={g.label} role="group" aria-label={g.displayLabel} style={{ display: "flex", flexDirection: "column", gap: 1 }}>
              <div
                style={{
                  paddingBottom: 2,
                  paddingInline: 8,
                  paddingTop: groupIndex === 0 ? 3 : 8,
                  ...text(12, FAINT, 500),
                  lineHeight: "15px",
                }}
              >
                {g.displayLabel}
              </div>
              {g.sections.map((s) => {
                const on = s.path === canonicalActivePath;
                const Icon = s.icon;
                return (
                  <button
                    key={s.path}
                    type="button"
                    aria-current={on ? "page" : undefined}
                    data-settings-section={s.path}
                    data-settings-live="true"
                    {...sectionPrewarm.propsFor(s.path, !on)}
                    onClick={() => onOpen(s.path)}
                    style={{
                      all: "unset",
                      boxSizing: "border-box",
                      alignItems: "center",
                      border: "1px solid transparent",
                      borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                      display: "flex",
                      flexShrink: 0,
                      gap: 9,
                      height: 28,
                      paddingInline: 8,
                      cursor: "pointer",
                      color: on ? INK : MUTED,
                      ...(on
                        ? {
                            backgroundColor: "var(--surface-row-selected, var(--goat2-row-selected, #EAEAEA))",
                          }
                        : {}),
                    }}
                  >
                    <Icon size={15} />
                    <span
                      style={{
                        flex: 1,
                        minWidth: 0,
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                        fontFamily: "var(--font-sans, system-ui, sans-serif)",
                        fontSize: 13,
                        lineHeight: "16px",
                        color: on ? INK : "var(--fg-secondary, var(--goat2-ink-secondary, #3C3C3C))",
                        ...(on ? { fontWeight: 500 } : {}),
                      }}
                    >
                      {s.displayLabel}
                    </span>
                    {s.path === SETTINGS_MEMORY_STORAGE_PATH && memoryReviewPending ? (
                      <StatusPill dot tone="warn" data-settings-memory-review="" label={webT("settings.memory.dreamReview.pendingBadge")} />
                    ) : null}
                  </button>
                );
              })}
            </div>
          ))}
        </div>
      )}
    </nav>
  );
}
