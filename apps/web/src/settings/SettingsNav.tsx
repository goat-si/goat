// 4-group · 10-page Settings sidebar + `Fleet & Devices ↗` jump + universal `← Back to [prev] (Esc)` (IA-RULE-03/04).
// Uses unified 1.75px monochrome SVG glyphs and the single Settings search registry (no vertical scroll on 13" screens).
import { useEffect, useRef, useState, type ComponentType, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { scrollToSettingsTarget, setV1Location } from "@v1/surfaces";
import { XIcon } from "../v1/components/solar/index.tsx";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import {
  SETTINGS_ACCOUNT_PATH,
  SETTINGS_APPEARANCE_PATH,
  SETTINGS_BOTS_CHANNELS_PATH,
  SETTINGS_COMPUTER_USE_PATH,
  SETTINGS_GENERAL_PATH,
  SETTINGS_MEMORY_STORAGE_PATH,
  SETTINGS_PROJECTS_GIT_PATH,
  SETTINGS_PROVIDERS_PATH,
  SETTINGS_SECURITY_SYSTEM_PATH,
  SETTINGS_SKILLS_MCP_PATH,
  resolveSettingsRoute,
} from "./SettingsMode.tsx";
import { permissionsAvailable } from "./PermissionsPage.tsx";
import { normalizeSettingsQuery, rankSettingsEntry, SETTINGS_SEARCH_ENTRIES, type SettingsSearchEntry } from "./settingsSearch.ts";
import { EXTRA_SETTINGS_SEARCH_ENTRIES } from "./settingsSearchExtra.ts";
import {
  SettingsAccountSvg,
  SettingsAppearanceSvg,
  SettingsArrowLeftSvg,
  SettingsBotsChannelsSvg,
  SettingsComputerUseSvg,
  SettingsExternalArrowSvg,
  SettingsFleetSvg,
  SettingsMemoryStorageSvg,
  SettingsProjectsGitSvg,
  SettingsProvidersSvg,
  SettingsSecuritySystemSvg,
  SettingsSkillsMcpSvg,
  SettingsSlidersSvg,
} from "./settingsNavIcons.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useWebLocale, useWebT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";

export interface SettingsSection {
  readonly path: string;
  readonly label: string;
  readonly labelKey?: WebTranslationKey;
  readonly icon: ComponentType<{ size?: number }>;
  readonly live: boolean;
  readonly jumpTo?: "fleet";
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

export const SETTINGS_FLEET_JUMP_PATH = "/fleet";

/** 4 groups · 10 canonical pages + 1 Fleet & Devices jump (fits 13" screens with zero scroll). */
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
      { path: SETTINGS_COMPUTER_USE_PATH, label: "Computer use", labelKey: "settings.section.computerUse", icon: SettingsComputerUseSvg, live: true },
      { path: SETTINGS_SECURITY_SYSTEM_PATH, label: "Security & System", labelKey: "settings.section.securitySystem", icon: SettingsSecuritySystemSvg, live: true },
      {
        path: SETTINGS_FLEET_JUMP_PATH,
        label: "Fleet & Devices",
        labelKey: "settings.section.fleetDevices",
        icon: SettingsFleetSvg,
        live: true,
        jumpTo: "fleet",
      },
    ],
  },
];

export function settingsSection(path: string): SettingsSection | null {
  const direct = SETTINGS_GROUPS.flatMap((g) => g.sections).find((s) => s.path === path);
  if (direct) return direct;
  const resolved = resolveSettingsRoute(path);
  if (resolved.kind === "redirect-mode") {
    if (resolved.patch.mode === "fleet") {
      return SETTINGS_GROUPS.flatMap((g) => g.sections).find((s) => s.jumpTo === "fleet") ?? null;
    }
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
  if (targetId === "font-smoothing" && typeof navigator !== "undefined") {
    return /mac/i.test(navigator.platform ?? "");
  }
  return false;
}

function revealTargetBeforeScroll(targetId: string): void {
  if (!isAdvancedTypographyTargetId(targetId) || typeof window === "undefined") return;
  try {
    window.localStorage.setItem(TYPOGRAPHY_ADVANCED_KEY, "true");
  } catch {
    // Ignore storage failures when expanding advanced typography.
  }
}

export function searchSettingsNav(query: string): ReadonlyArray<SettingsSearchEntry> {
  const normalized = normalizeSettingsQuery(query);
  if (normalized.length === 0) return [];
  const tokens = normalized.split(" ");
  const macPermissionsOk = permissionsAvailable();
  const ranked: Array<{ readonly item: SettingsSearchEntry; readonly score: number; readonly index: number }> = [];

  for (let index = 0; index < UNIFIED_NAV_SEARCH_ITEMS.length; index += 1) {
    const item = UNIFIED_NAV_SEARCH_ITEMS[index];
    if (!item) continue;
    if (item.macOnly && !macPermissionsOk) continue;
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

function sectionIconForPath(targetPath: string): ComponentType<{ size?: number }> {
  return settingsSection(targetPath)?.icon ?? SettingsSlidersSvg;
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
  onOpenFleet,
  returnControl,
  memoryReviewPending = false,
}: {
  readonly path: string;
  readonly onOpen: (path: string, hash?: string) => void;
  readonly onOpenFleet?: (() => void) | undefined;
  readonly returnControl?: SettingsNavReturnProps | null | undefined;
  readonly memoryReviewPending?: boolean;
}) {
  const locale = useWebLocale();
  const webT = useWebT();
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const returnRef = useRef(returnControl);
  returnRef.current = returnControl;

  const resolvedActive = resolveSettingsRoute(path);
  const canonicalActivePath = resolvedActive.kind === "settings" ? resolvedActive.canonicalPath : path;

  // "/" focuses settings search; "Escape" returns to the previous workspace when not editing or inside a modal.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (isImeComposingEvent(e)) return;
      const target = e.target;
      const inEditable =
        target instanceof Element &&
        Boolean(target.closest("input, textarea, select, [contenteditable=true]"));
      if (e.key === "/" && !e.metaKey && !e.ctrlKey && !e.altKey && !inEditable) {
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
        !e.defaultPrevented &&
        !inEditable &&
        !document.querySelector('[role="dialog"], [role="alertdialog"], [role="menu"], [data-sidebar-overlay="true"]') &&
        returnRef.current
      ) {
        e.preventDefault();
        returnRef.current.onReturn();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const isSearching = query.trim().length > 0;
  const results = isSearching ? searchSettingsNav(query) : [];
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
    const resolved = resolveSettingsRoute(item.path, undefined, item.targetId ? `#${item.targetId}` : undefined);
    const samePage = resolved.kind === "settings" && resolved.canonicalPath === canonicalActivePath;
    if (item.targetId) {
      revealTargetBeforeScroll(item.targetId);
    }
    onOpen(item.path, item.targetId ? `#${item.targetId}` : undefined);
    if (item.targetId && resolved.kind === "settings") {
      setV1Location({ pathname: resolved.canonicalPath, hash: `#${item.targetId}`, search: {} });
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

  return (
    <nav
      aria-label={webT("settings.nav.ariaLabel")}
      data-settings-nav=""
      style={{
        alignSelf: "stretch",
        backgroundColor: "var(--goat2-sidebar, #FAFAFA)",
        borderRight: "1px solid var(--goat2-border, #ECECEC)",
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
              borderRadius: 8,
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
                border: "1px solid var(--goat2-border-strong, #DADADA)",
                borderRadius: 4,
                flexShrink: 0,
                paddingBlock: 1,
                paddingInline: 4,
                ...text(11, FAINT),
                lineHeight: "12px",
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
                all: "unset",
                alignItems: "center",
                borderRadius: 6,
                color: FAINT,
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
        style={{
          alignItems: "center",
          backgroundColor: "var(--goat2-input-bg, #EDEDED)",
          borderRadius: 8,
          display: "flex",
          flexShrink: 0,
          gap: 8,
          height: 30,
          paddingInline: 9,
        }}
      >
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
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
          style={{ all: "unset", flex: 1, minWidth: 0, fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13, lineHeight: "16px", color: INK }}
        />
        {isSearching ? (
          <button
            type="button"
            aria-label={webT("settings.nav.clearSearchAria")}
            onClick={() => {
              clearSearch();
              input.current?.focus();
            }}
            style={{ all: "unset", alignItems: "center", borderRadius: 4, color: FAINT, cursor: "pointer", display: "inline-flex", height: 18, justifyContent: "center", width: 18 }}
          >
            <XIcon size={12} />
          </button>
        ) : (
          <span aria-hidden="true" style={{ border: "1px solid var(--goat2-border-strong, #DADADA)", borderRadius: 4, paddingBlock: 1, paddingInline: 5, ...text(12, FAINT), lineHeight: "14px" }}>/</span>
        )}
      </label>

      {isSearching ? (
        results.length === 0 ? (
          <div role="status" style={{ ...text(12, FAINT), padding: "12px 8px" }}>{webT("settings.nav.noMatches")}</div>
        ) : (
          <div
            id={RESULTS_LISTBOX_ID}
            role="listbox"
            aria-label={webT("settings.nav.resultsAria")}
            style={{ display: "flex", flexDirection: "column", gap: 2, paddingTop: 4 }}
          >
            {results.map((item, index) => {
              const active = index === clampedActiveIndex;
              const Icon = sectionIconForPath(item.path);
              const subtitle =
                item.section !== item.pageLabel && item.title !== item.pageLabel
                  ? `${item.pageLabel} · ${item.section}`
                  : item.pageLabel;
              return (
                <button
                  key={item.id}
                  id={`settings-nav-search-result-${item.id}`}
                  type="button"
                  role="option"
                  aria-selected={active}
                  data-settings-search-result={item.id}
                  tabIndex={-1}
                  onClick={() => openSearchResult(item)}
                  style={{
                    all: "unset",
                    boxSizing: "border-box",
                    alignItems: "flex-start",
                    borderRadius: 8,
                    cursor: "pointer",
                    display: "flex",
                    flexShrink: 0,
                    gap: 10,
                    minHeight: 36,
                    padding: "6px 8px",
                    color: active ? INK : "var(--goat2-muted, #5D5D5D)",
                    ...(active ? { backgroundColor: "var(--goat2-row-selected, #EAEAEA)" } : {}),
                  }}
                >
                  <span style={{ alignItems: "center", display: "inline-flex", flexShrink: 0, paddingTop: 1 }}>
                    <Icon size={15} />
                  </span>
                  <span style={{ display: "flex", flex: 1, flexDirection: "column", minWidth: 0, textAlign: "left" }}>
                    <span style={{ fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13, fontWeight: 500, lineHeight: "16px", color: INK, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {item.title}
                    </span>
                    <span style={{ ...text(12, FAINT), lineHeight: "14px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {subtitle}
                    </span>
                  </span>
                </button>
              );
            })}
          </div>
        )
      ) : (
        <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          {groups.map((g, groupIndex) => (
            <div key={g.label} role="group" aria-label={g.displayLabel} style={{ display: "flex", flexDirection: "column", gap: 1 }}>
              <div
                style={{
                  paddingBottom: 3,
                  paddingInline: 8,
                  paddingTop: groupIndex === 0 ? 4 : 9,
                  ...text(12, FAINT, 500),
                  lineHeight: "15px",
                }}
              >
                {g.displayLabel}
              </div>
              {g.sections.map((s) => {
                const isJump = s.jumpTo === "fleet";
                const on = !isJump && s.path === canonicalActivePath;
                const Icon = s.icon;
                return (
                  <button
                    key={s.path}
                    type="button"
                    aria-current={on ? "page" : undefined}
                    data-settings-section={s.path}
                    data-settings-live="true"
                    data-settings-jump={isJump ? s.jumpTo : undefined}
                    onClick={() => {
                      if (isJump && onOpenFleet) onOpenFleet();
                      else onOpen(s.path);
                    }}
                    style={{
                      all: "unset",
                      boxSizing: "border-box",
                      alignItems: "center",
                      border: on ? "1px solid var(--border-bevel-inner, var(--goat2-border, #ECECEC))" : "1px solid transparent",
                      borderRadius: 8,
                      display: "flex",
                      flexShrink: 0,
                      gap: 9,
                      height: 29,
                      paddingInline: 8,
                      cursor: "pointer",
                      color: on ? INK : "var(--goat2-muted, #5D5D5D)",
                      ...(on
                        ? {
                            backgroundColor: "var(--goat2-row-selected, #EAEAEA)",
                            boxShadow: "inset 0 1px 0 var(--bevel-highlight, rgba(255,255,255,0.6)), 0 1px 2px var(--bevel-contact-shadow, rgba(0,0,0,0.03))",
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
                        fontFamily: '"SF Pro", system-ui, sans-serif',
                        fontSize: 13,
                        lineHeight: "16px",
                        color: on ? INK : "var(--goat2-ink-secondary, #3C3C3C)",
                        ...(on ? { fontWeight: 500 } : {}),
                      }}
                    >
                      {s.displayLabel}
                    </span>
                    {s.path === SETTINGS_MEMORY_STORAGE_PATH && memoryReviewPending ? (
                      <span
                        data-settings-memory-review=""
                        style={{
                          ...text(11, MUTED, 600),
                          backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                          border: "1px solid var(--goat2-border-strong, #DADADA)",
                          borderRadius: 999,
                          flexShrink: 0,
                          padding: "1px 6px",
                        }}
                      >
                        {webT("settings.memory.dreamReview.pendingBadge")}
                      </span>
                    ) : null}
                    {isJump ? (
                      <span aria-hidden="true" style={{ color: FAINT, display: "inline-flex", flexShrink: 0 }}>
                        <SettingsExternalArrowSvg size={13} />
                      </span>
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
