// Wave 6-W2: Global Command Palette (Cmd+K / Ctrl+K) + Global Thread Search UI.
// Adapts GOAT 1's CommandPalette UX (916b5ccc1b2) to GOAT 2's host state and light/dark CSS tokens,
// while leaving P5-U's AddProjectPalette (`open: "add-project"`) 100% intact.
import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import type { Project, ThreadCard } from "@goat2/contracts-rs";
import { useTheme, type ThemeMode } from "@v1/surfaces";
import { isMacPlatform } from "../ui-state/shortcuts.ts";
import { buildPaletteGroups, type PaletteIconKind, type PaletteItem } from "./items.ts";
import {
  DEFAULT_REMOTE_SEARCH_DEBOUNCE_MS,
  usePaletteRemoteThreadSearch,
  type HostThreadSearcher,
} from "./search.ts";

export interface CommandPaletteProps {
  readonly open: boolean;
  readonly initialQuery?: string;
  readonly onClose: () => void;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly projects: ReadonlyArray<Project>;
  readonly connected: boolean;
  readonly hostSearcher?: HostThreadSearcher | null;
  readonly remoteSearchDebounceMs?: number;
  readonly now?: () => Date;
  readonly platform?: string;
  readonly onOpenThread: (threadId: string, messageId?: string) => void;
  readonly onOpenBot: (botId: string) => void;
  readonly onSelectProject: (project: Project) => void;
  readonly onNewThread: () => void;
  readonly onToggleSidebar: () => void;
  readonly onToggleRightPanel: () => void;
  readonly onToggleDiff: () => void;
  readonly onAddProject: () => void;
  readonly onOpenInbox: () => void;
  readonly onOpenAgents: () => void;
  readonly onOpenBots: () => void;
  readonly onOpenProviders: () => void;
  readonly onOpenSettings: (path: string) => void;
}

function PaletteIcon({ kind }: { readonly kind: PaletteIconKind }): ReactNode {
  const common = {
    width: 15,
    height: 15,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.8,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    "aria-hidden": true as const,
    style: { flexShrink: 0 },
  };

  switch (kind) {
    case "thread":
      return (
        <svg {...common}>
          <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
        </svg>
      );
    case "bot":
      return (
        <svg {...common}>
          <rect x="4" y="8" width="16" height="12" rx="3" />
          <path d="M12 4v4" />
          <circle cx="9.5" cy="14" r="1" fill="currentColor" stroke="none" />
          <circle cx="14.5" cy="14" r="1" fill="currentColor" stroke="none" />
        </svg>
      );
    case "project":
      return (
        <svg {...common}>
          <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
        </svg>
      );
    case "add-project":
      return (
        <svg {...common}>
          <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
          <path d="M12 11v6M9 14h6" />
        </svg>
      );
    case "new-thread":
      return (
        <svg {...common}>
          <path d="M12 20h9" />
          <path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z" />
        </svg>
      );
    case "sidebar":
      return (
        <svg {...common}>
          <rect x="3" y="4" width="18" height="16" rx="2" />
          <path d="M9 4v16" />
        </svg>
      );
    case "panel":
      return (
        <svg {...common}>
          <rect x="3" y="4" width="18" height="16" rx="2" />
          <path d="M15 4v16" />
        </svg>
      );
    case "diff":
      return (
        <svg {...common}>
          <path d="M12 5v14" />
          <path d="M5 12h14" />
          <rect x="3" y="3" width="18" height="18" rx="3" />
        </svg>
      );
    case "theme-system":
      return (
        <svg {...common}>
          <rect x="3" y="4" width="18" height="12" rx="2" />
          <path d="M8 20h8M12 16v4" />
        </svg>
      );
    case "theme-light":
      return (
        <svg {...common}>
          <circle cx="12" cy="12" r="4" />
          <path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M4.93 19.07l1.41-1.41M17.66 6.34l1.41-1.41" />
        </svg>
      );
    case "theme-dark":
      return (
        <svg {...common}>
          <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" />
        </svg>
      );
    case "inbox":
      return (
        <svg {...common}>
          <polyline points="22 12 16 12 14 15 10 15 8 12 2 12" />
          <path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z" />
        </svg>
      );
    case "agents":
      return (
        <svg {...common}>
          <rect x="2" y="3" width="20" height="7" rx="2" />
          <rect x="2" y="14" width="20" height="7" rx="2" />
        </svg>
      );
    case "providers":
      return (
        <svg {...common}>
          <path d="M12 2v4M12 18v4M4.93 4.93l2.83 2.83M16.24 16.24l2.83 2.83M2 12h4M18 12h4" />
          <circle cx="12" cy="12" r="3" />
        </svg>
      );
    case "settings":
      return (
        <svg {...common}>
          <circle cx="12" cy="12" r="3" />
          <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.6.85 1 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
        </svg>
      );
  }
}

function StatusDot({ status }: { readonly status: string }): ReactNode {
  let color = "var(--goat2-faint, #8F8F8F)";
  if (status === "running") color = "var(--goat2-accent-blue, #0169CC)";
  else if (status === "needs_approval" || status === "needs_input") color = "#D97706";
  else if (status === "failed") color = "#DC2626";
  else return null;
  return (
    <span
      aria-hidden="true"
      style={{
        width: 6,
        height: 6,
        borderRadius: 999,
        backgroundColor: color,
        flexShrink: 0,
      }}
    />
  );
}

export function CommandPalette(props: CommandPaletteProps) {
  const {
    open,
    initialQuery = "",
    onClose,
    cards,
    projects,
    connected,
    hostSearcher = null,
    remoteSearchDebounceMs = DEFAULT_REMOTE_SEARCH_DEBOUNCE_MS,
    now,
    platform,
    onOpenThread,
    onOpenBot,
    onSelectProject,
    onNewThread,
    onToggleSidebar,
    onToggleRightPanel,
    onToggleDiff,
    onAddProject,
    onOpenInbox,
    onOpenAgents,
    onOpenBots,
    onOpenProviders,
    onOpenSettings,
  } = props;

  const { theme, setTheme } = useTheme();
  const [query, setQuery] = useState(initialQuery);
  const [activeIndex, setActiveIndex] = useState(0);

  const listboxId = useId();
  const inputRef = useRef<HTMLInputElement | null>(null);
  const openerRef = useRef<HTMLElement | null>(null);
  const optionRefs = useRef<Map<string, HTMLDivElement>>(new Map());
  const skipFocusRestoreRef = useRef(false);
  const wasOpenRef = useRef(false);

  const isMac = isMacPlatform(
    platform ?? (typeof navigator !== "undefined" ? navigator.platform : ""),
  );

  // Capture opener on open, reset query/highlight, focus input; restore opener on close.
  useEffect(() => {
    if (open && !wasOpenRef.current) {
      skipFocusRestoreRef.current = false;
      openerRef.current =
        typeof document !== "undefined" && document.activeElement instanceof HTMLElement
          ? document.activeElement
          : null;
      setQuery(initialQuery);
      setActiveIndex(0);
      // Focus synchronously when mounted, plus next frame safeguard if portal just attached.
      inputRef.current?.focus();
    } else if (!open && wasOpenRef.current) {
      const opener = openerRef.current;
      openerRef.current = null;
      if (!skipFocusRestoreRef.current && opener && opener.isConnected) {
        opener.focus();
      }
      skipFocusRestoreRef.current = false;
    }
    wasOpenRef.current = open;
  }, [initialQuery, open]);

  // Keep input focused once portal renders.
  useEffect(() => {
    if (!open) return;
    inputRef.current?.focus();
  }, [open]);

  const remoteSearch = usePaletteRemoteThreadSearch({
    query,
    active: open,
    connected,
    searcher: hostSearcher,
    debounceMs: remoteSearchDebounceMs,
  });

  const handleSetTheme = useCallback(
    (mode: ThemeMode) => {
      setTheme(mode);
    },
    [setTheme],
  );

  const { groups, flatItems } = useMemo(
    () =>
      buildPaletteGroups({
        query,
        cards,
        projects,
        remoteMatches: remoteSearch.matches,
        theme,
        isMac,
        now: now ? now() : new Date(),
        onOpenThread,
        onOpenBot,
        onSelectProject,
        onNewThread,
        onToggleSidebar,
        onToggleRightPanel,
        onToggleDiff,
        onSetTheme: handleSetTheme,
        onAddProject,
        onOpenInbox,
        onOpenAgents,
        onOpenBots,
        onOpenProviders,
        onOpenSettings,
      }),
    [
      cards,
      handleSetTheme,
      isMac,
      now,
      onAddProject,
      onNewThread,
      onOpenAgents,
      onOpenBot,
      onOpenBots,
      onOpenInbox,
      onOpenProviders,
      onOpenSettings,
      onOpenThread,
      onSelectProject,
      onToggleDiff,
      onToggleRightPanel,
      onToggleSidebar,
      projects,
      query,
      remoteSearch.matches,
      theme,
    ],
  );

  const clampedActiveIndex =
    flatItems.length === 0 ? -1 : Math.min(Math.max(activeIndex, 0), flatItems.length - 1);
  const activeItem: PaletteItem | null =
    clampedActiveIndex >= 0 ? (flatItems[clampedActiveIndex] ?? null) : null;

  useEffect(() => {
    setActiveIndex(0);
  }, [query]);

  useEffect(() => {
    if (!open || !activeItem) return;
    const node = optionRefs.current.get(activeItem.id);
    if (node && typeof node.scrollIntoView === "function") {
      node.scrollIntoView({ block: "nearest" });
    }
  }, [activeItem, open]);

  const executeItem = useCallback(
    (item: PaletteItem) => {
      // Actions that switch views or open another palette manage focus themselves.
      if (item.category !== "actions" || item.id === "action:add-project" || item.id === "action:new-thread") {
        skipFocusRestoreRef.current = true;
      }
      onClose();
      item.onSelect();
    },
    [onClose],
  );

  // Capture Escape at window level while open so it ALWAYS closes the palette and never stops a turn.
  useEffect(() => {
    if (!open) return;
    const onWindowKeyDown = (event: KeyboardEvent) => {
      if (event.isComposing || event.keyCode === 229) return;
      if (event.key === "Escape" && !event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey) {
        event.preventDefault();
        event.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onWindowKeyDown, true);
    return () => window.removeEventListener("keydown", onWindowKeyDown, true);
  }, [onClose, open]);

  const onInputKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onClose();
      return;
    }
    if (flatItems.length === 0) return;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setActiveIndex((prev) => (prev + 1) % flatItems.length);
      return;
    }
    if (event.key === "ArrowUp") {
      event.preventDefault();
      setActiveIndex((prev) => (prev - 1 + flatItems.length) % flatItems.length);
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      if (activeItem) executeItem(activeItem);
    }
  };

  if (!open || typeof document === "undefined") return null;

  let runningFlatIdx = 0;
  const activeOptionDomId = activeItem ? `${listboxId}-opt-${clampedActiveIndex}` : undefined;

  const dialog = (
    <div
      data-command-palette=""
      data-testid="command-palette-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) {
          e.preventDefault();
          onClose();
        }
      }}
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 1000,
        display: "flex",
        alignItems: "flex-start",
        justifyContent: "center",
        paddingTop: "min(14vh, 112px)",
        paddingInline: 16,
        backgroundColor: "rgba(0, 0, 0, 0.36)",
        backdropFilter: "blur(2px)",
        boxSizing: "border-box",
        fontFamily: '"SF Pro", system-ui, -apple-system, sans-serif',
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="Command palette"
        data-testid="command-palette-dialog"
        style={{
          width: "min(620px, 100%)",
          maxHeight: "min(72vh, 560px)",
          display: "flex",
          flexDirection: "column",
          overflow: "hidden",
          borderRadius: 14,
          backgroundColor: "var(--goat2-surface, #FFFFFF)",
          color: "var(--goat2-ink, #0D0D0D)",
          border: "1px solid var(--goat2-border-strong, #DADADA)",
          boxShadow: "0 20px 56px rgba(0, 0, 0, 0.24), 0 2px 8px rgba(0, 0, 0, 0.08)",
        }}
      >
        {/* Search input header */}
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 10,
            padding: "12px 14px",
            borderBottom: "1px solid var(--goat2-border, #ECECEC)",
            flexShrink: 0,
          }}
        >
          <svg
            width="16"
            height="16"
            viewBox="0 0 24 24"
            aria-hidden="true"
            style={{ flexShrink: 0, color: "var(--goat2-muted, #5D5D5D)" }}
          >
            <circle
              cx="11"
              cy="11"
              r="7.5"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.9"
            />
            <path
              d="m20 20-3.8-3.8"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.9"
              strokeLinecap="round"
            />
          </svg>
          <input
            ref={inputRef}
            type="text"
            role="combobox"
            aria-expanded="true"
            aria-autocomplete="list"
            aria-controls={listboxId}
            aria-activedescendant={activeOptionDomId}
            aria-label="Search threads, projects, commands, and settings"
            placeholder="Search threads, projects, commands, or settings…"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={onInputKeyDown}
            autoComplete="off"
            autoCorrect="off"
            spellCheck={false}
            style={{
              all: "unset",
              flex: 1,
              minWidth: 0,
              fontSize: 14,
              lineHeight: "20px",
              color: "var(--goat2-ink, #0D0D0D)",
            }}
          />
          {query ? (
            <button
              type="button"
              aria-label="Clear search"
              onClick={() => {
                setQuery("");
                inputRef.current?.focus();
              }}
              style={{
                all: "unset",
                cursor: "pointer",
                fontSize: 12,
                lineHeight: "16px",
                padding: "2px 6px",
                borderRadius: 6,
                color: "var(--goat2-muted, #5D5D5D)",
                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              }}
            >
              Clear
            </button>
          ) : null}
          <kbd
            aria-hidden="true"
            style={{
              fontSize: 11,
              lineHeight: "14px",
              padding: "2px 6px",
              borderRadius: 5,
              border: "1px solid var(--goat2-border-strong, #DADADA)",
              color: "var(--goat2-faint, #8F8F8F)",
              backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              fontFamily: "inherit",
            }}
          >
            {isMac ? "⌘K" : "Ctrl+K"}
          </kbd>
        </div>

        {/* Optional remote search status / error notice */}
        {remoteSearch.statusMessage ? (
          <div
            role="status"
            data-testid="command-palette-search-status"
            style={{
              padding: "6px 14px",
              fontSize: 12,
              lineHeight: "16px",
              color: "var(--goat2-muted, #5D5D5D)",
              backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              borderBottom: "1px solid var(--goat2-border, #ECECEC)",
              flexShrink: 0,
            }}
          >
            {remoteSearch.statusMessage}
          </div>
        ) : null}

        {/* Results listbox */}
        <div
          id={listboxId}
          role="listbox"
          aria-label="Command palette results"
          aria-busy={remoteSearch.loading || undefined}
          style={{
            flex: 1,
            minHeight: 0,
            overflowY: "auto",
            padding: 8,
          }}
        >
          {groups.length === 0 ? (
            <div
              data-testid="command-palette-empty"
              style={{
                padding: "36px 16px",
                textAlign: "center",
                fontSize: 13,
                lineHeight: "18px",
                color: "var(--goat2-muted, #5D5D5D)",
              }}
            >
              {remoteSearch.loading
                ? "Searching threads…"
                : "No matching threads, projects, commands, or settings."}
            </div>
          ) : (
            groups.map((group) => {
              const groupHeadingId = `${listboxId}-group-${group.id}`;
              return (
                <div
                  key={group.id}
                  role="group"
                  aria-labelledby={groupHeadingId}
                  data-palette-group={group.id}
                  style={{ marginBottom: 6 }}
                >
                  <div
                    id={groupHeadingId}
                    style={{
                      padding: "6px 10px 4px",
                      fontSize: 11,
                      fontWeight: 600,
                      letterSpacing: "0.02em",
                      textTransform: "uppercase",
                      color: "var(--goat2-faint, #8F8F8F)",
                    }}
                  >
                    {group.label}
                  </div>
                  {group.items.map((item) => {
                    const idx = runningFlatIdx++;
                    const isSelected = idx === clampedActiveIndex;
                    const domId = `${listboxId}-opt-${idx}`;
                    return (
                      <div
                        key={item.id}
                        id={domId}
                        ref={(el) => {
                          if (el) optionRefs.current.set(item.id, el);
                          else optionRefs.current.delete(item.id);
                        }}
                        role="option"
                        aria-selected={isSelected}
                        data-palette-item={item.id}
                        onMouseEnter={() => setActiveIndex(idx)}
                        onMouseDown={(e) => {
                          e.preventDefault();
                        }}
                        onClick={() => executeItem(item)}
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: 10,
                          padding: "8px 10px",
                          borderRadius: 8,
                          cursor: "pointer",
                          backgroundColor: isSelected
                            ? "var(--goat2-row-selected, #EAEAEA)"
                            : "transparent",
                          color: "var(--goat2-ink, #0D0D0D)",
                        }}
                      >
                        <span
                          style={{
                            display: "inline-flex",
                            alignItems: "center",
                            justifyContent: "center",
                            width: 24,
                            height: 24,
                            borderRadius: 6,
                            flexShrink: 0,
                            color: isSelected
                              ? "var(--goat2-ink, #0D0D0D)"
                              : "var(--goat2-muted, #5D5D5D)",
                            backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                          }}
                        >
                          <PaletteIcon kind={item.icon} />
                        </span>
                        <div style={{ flex: 1, minWidth: 0 }}>
                          <div
                            style={{
                              display: "flex",
                              alignItems: "center",
                              gap: 6,
                              minWidth: 0,
                            }}
                          >
                            {item.status ? <StatusDot status={item.status} /> : null}
                            <span
                              style={{
                                fontSize: 13,
                                fontWeight: 500,
                                lineHeight: "18px",
                                whiteSpace: "nowrap",
                                overflow: "hidden",
                                textOverflow: "ellipsis",
                              }}
                            >
                              {item.title}
                            </span>
                            {item.badge ? (
                              <span
                                style={{
                                  fontSize: 11,
                                  lineHeight: "14px",
                                  padding: "1px 6px",
                                  borderRadius: 999,
                                  flexShrink: 0,
                                  backgroundColor: item.active
                                    ? "var(--goat2-accent-blue, #0169CC)"
                                    : "var(--goat2-surface-muted, #F3F3F3)",
                                  color: item.active
                                    ? "var(--goat2-primary-ink, #FFFFFF)"
                                    : "var(--goat2-muted, #5D5D5D)",
                                }}
                              >
                                {item.badge}
                              </span>
                            ) : null}
                          </div>
                          {item.subtitle ? (
                            <div
                              style={{
                                fontSize: 12,
                                lineHeight: "16px",
                                color: "var(--goat2-muted, #5D5D5D)",
                                whiteSpace: "nowrap",
                                overflow: "hidden",
                                textOverflow: "ellipsis",
                              }}
                            >
                              {item.subtitle}
                            </div>
                          ) : null}
                          {item.snippet ? (
                            <div
                              data-palette-snippet=""
                              style={{
                                fontSize: 12,
                                lineHeight: "16px",
                                marginTop: 2,
                                color: "var(--goat2-ink-secondary, #3C3C3C)",
                                whiteSpace: "nowrap",
                                overflow: "hidden",
                                textOverflow: "ellipsis",
                              }}
                            >
                              {item.snippet}
                            </div>
                          ) : null}
                        </div>
                        {item.shortcut ? (
                          <kbd
                            aria-hidden="true"
                            style={{
                              fontSize: 11,
                              lineHeight: "14px",
                              padding: "2px 6px",
                              borderRadius: 5,
                              flexShrink: 0,
                              border: "1px solid var(--goat2-border-strong, #DADADA)",
                              color: "var(--goat2-muted, #5D5D5D)",
                              backgroundColor: "var(--goat2-surface, #FFFFFF)",
                              fontFamily: "inherit",
                            }}
                          >
                            {item.shortcut}
                          </kbd>
                        ) : item.trailing ? (
                          <span
                            style={{
                              fontSize: 11,
                              lineHeight: "16px",
                              flexShrink: 0,
                              color: "var(--goat2-faint, #8F8F8F)",
                            }}
                          >
                            {item.trailing}
                          </span>
                        ) : null}
                      </div>
                    );
                  })}
                </div>
              );
            })
          )}
        </div>

        {/* Footer keyboard hints */}
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            padding: "8px 14px",
            borderTop: "1px solid var(--goat2-border, #ECECEC)",
            backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            fontSize: 11,
            lineHeight: "14px",
            color: "var(--goat2-muted, #5D5D5D)",
            flexShrink: 0,
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
            <span>↑↓ Navigate</span>
            <span>↵ Select</span>
            <span>Esc Close</span>
          </div>
          <div>{remoteSearch.loading ? "Searching messages…" : `${flatItems.length} result${flatItems.length === 1 ? "" : "s"}`}</div>
        </div>
      </div>
    </div>
  );

  return createPortal(dialog, document.body);
}
