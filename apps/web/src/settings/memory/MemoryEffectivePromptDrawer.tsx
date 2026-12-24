import { HostErrorText } from "../../i18n/HostErrorText";
import { useEffect, useId, useRef, useState } from "react";
import type { MemoryEffectivePromptPreview, MemoryEffectivePromptSlot } from "../../host/memory.ts";
import { useWebT, webT } from "../../i18n/index.ts";
import { Chevron, FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { AlertTriangleIcon, EyeIcon, XIcon } from "./memoryIcons.tsx";
import { attachModalFocusTrap } from "./memoryPageHelpers.ts";
import "./memoryStyles.css";
import "../../i18n/groups/providerSetup.ts";

export interface MemoryEffectivePromptDrawerBot {
  readonly botId: string;
  readonly name: string;
  readonly excludeSharedMemory?: boolean | undefined;
}

export interface MemoryEffectivePromptDrawerProps {
  readonly open: boolean;
  readonly loading: boolean;
  readonly error: string | null;
  readonly preview: MemoryEffectivePromptPreview | null;
  readonly selectedBotId: string | null;
  readonly bots: readonly MemoryEffectivePromptDrawerBot[];
  readonly onSelectBot: (botId: string | null) => void;
  readonly onClose: () => void;
}

function slotDisplayName(slot: MemoryEffectivePromptSlot): string {
  switch (slot.slot) {
    case "user":
      return webT("settings.memory.prompt.userProfile");
    case "global_rules":
      return webT("settings.memory.prompt.globalRules");
    case "bot":
      return webT("settings.memory.prompt.botMemory");
    case "taxonomy":
      return webT("settings.memory.prompt.taxonomy");
    default:
      return slot.slot;
  }
}

function promptReason(reason: string | undefined): string | undefined {
  if (reason === "missing") return webT("settings.memory.prompt.missing");
  if (reason === "empty") return webT("settings.memory.prompt.empty");
  if (reason === "unverified") return webT("settings.memory.prompt.unverified");
  if (reason === "read_error") return webT("settings.memory.prompt.readError");
  if (reason === "excluded_shared_memory") return webT("settings.memory.prompt.excludedByBot");
  if (reason === "Not loaded or empty") return webT("settings.memory.prompt.notLoadedOrEmpty");
  if (reason === "Excluded by bot shared memory isolation") return webT("settings.memory.prompt.excludedByBot");
  if (reason === "Filing guide only (never injected on normal turns)") return webT("providerSetup.promptFilingGuide");
  return reason;
}

function slotPercent(slot: MemoryEffectivePromptSlot): number {
  if (slot.charsBudget <= 0) return 0;
  return Math.max(0, Math.min(100, Math.round((slot.charsUsed / slot.charsBudget) * 100)));
}

function slotBarColor(slot: MemoryEffectivePromptSlot, percent: number): string {
  if (slot.truncatedChars > 0) return "var(--goat2-danger, #D83A3A)";
  if (percent > 85) return "var(--goat2-status-warn, #C27A0E)";
  return "var(--goat2-ink, #0D0D0D)";
}

export function MemoryEffectivePromptDrawer({
  open,
  loading,
  error,
  preview,
  selectedBotId,
  bots,
  onSelectBot,
  onClose,
}: MemoryEffectivePromptDrawerProps) {
  const webT = useWebT();
  const titleId = useId();
  const scopeSelectId = useId();
  const drawerRef = useRef<HTMLDivElement | null>(null);
  const [showRaw, setShowRaw] = useState(false);
  const [showMeta, setShowMeta] = useState(false);
  const [disclosureScope, setDisclosureScope] = useState<{ readonly open: boolean; readonly botId: string | null }>(() => ({
    open,
    botId: selectedBotId,
  }));
  if (disclosureScope.open !== open || disclosureScope.botId !== selectedBotId) {
    setDisclosureScope({ open, botId: selectedBotId });
    setShowMeta(false);
    setShowRaw(false);
  }
  const matchingPreview = preview && (preview.botId ?? null) === (selectedBotId ?? null) ? preview : null;

  // oxlint-disable-next-line goat/react-effect-budget -- Manage keyboard focus entry, Tab trap, Escape dismissal, and focus restore while the effective prompt preview drawer is open.
  useEffect(() => {
    if (!open) return;
    const detachFocus = drawerRef.current ? attachModalFocusTrap(drawerRef.current) : undefined;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      detachFocus?.();
    };
  }, [open, onClose]);

  if (!open) return null;

  return (
    <div
      data-memory-drawer=""
      data-memory-prompt-drawer-backdrop=""
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 1000,
        display: "flex",
        justifyContent: "flex-end",
        backgroundColor: "rgba(0, 0, 0, 0.3)",
      }}
    >
      <div
        ref={drawerRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-memory-prompt-drawer=""
        style={{
          boxSizing: "border-box",
          width: "min(520px, 100vw)",
          height: "100%",
          backgroundColor: "var(--surface-popover, var(--goat2-surface, #FFFFFF))",
          border: "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
          boxShadow: "-8px 0 28px rgba(0, 0, 0, 0.12)",
          display: "flex",
          flexDirection: "column",
          minHeight: 0,
        }}
      >
        <header
          style={{
            display: "flex",
            alignItems: "flex-start",
            justifyContent: "space-between",
            gap: 12,
            padding: "18px 20px 14px",
            borderBottom: `1px solid ${LINE}`,
            flexShrink: 0,
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
            <div style={{ display: "flex", alignItems: "center", gap: 8, color: INK }}>
              <EyeIcon size={16} />
              <h2 id={titleId} style={{ ...text(15, INK, 600), textWrap: "balance", margin: 0 }}>
                {webT("settings.memory.prompt.title")}
              </h2>
            </div>
            <p style={{ ...text(12, MUTED), lineHeight: 1.5, margin: 0, maxWidth: "65ch" }}>
              {webT("settings.memory.prompt.subtitle")}
            </p>
          </div>
          <button
            type="button"
            className="memory-icon-btn"
            aria-label={webT("settings.memory.prompt.close")}
            data-memory-prompt-close=""
            onClick={onClose}
            style={{
              all: "unset",
              boxSizing: "border-box",
              display: "inline-flex",
              alignItems: "center",
              justifyContent: "center",
              width: 28,
              height: 28,
              borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
              cursor: "pointer",
              color: MUTED,
              flexShrink: 0,
            }}
          >
            <XIcon size={16} />
          </button>
        </header>

        <div
          style={{
            flex: "1 1 0%",
            overflowY: "auto",
            padding: "16px 20px 24px",
            display: "flex",
            flexDirection: "column",
            gap: 14,
          }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              flexWrap: "wrap",
            }}
          >
            <label htmlFor={scopeSelectId} style={text(12, MUTED, 600)}>
              {webT("settings.memory.prompt.scopeLabel")}
            </label>
            <select
              className="goat2-select"
              id={scopeSelectId}
              data-memory-prompt-bot-select=""
              value={selectedBotId ?? ""}
              onChange={(event) => {
                const value = event.target.value;
                onSelectBot(value.length > 0 ? value : null);
              }}
              style={{
                boxSizing: "border-box",
                flex: "1 1 200px",
                minWidth: 0,
                height: 32,
                padding: "0 28px 0 10px",
                borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                border: "1px solid var(--goat2-border-strong, #DADADA)",
                backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                ...text(12, INK, 500),
                cursor: "pointer",
              }}
            >
              <option value="">{webT("settings.memory.prompt.sharedDefault")}</option>
              {bots.map((bot) => (
                <option key={bot.botId} value={bot.botId}>
                  {bot.name}
                </option>
              ))}
            </select>
          </div>

          {error ? (
            <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
              <HostErrorText message={error} />
            </div>
          ) : null}

          {loading && !matchingPreview ? (
            <div
              data-memory-prompt-loading=""
              style={{ display: "flex", flexDirection: "column", gap: 10 }}
            >
              <div className="memory-skeleton" style={{ height: 54, width: "100%" }} />
              <div className="memory-skeleton" style={{ height: 54, width: "100%" }} />
              <div className="memory-skeleton" style={{ height: 54, width: "100%" }} />
              <span style={text(12, MUTED)}>{webT("settings.memory.prompt.loading")}</span>
            </div>
          ) : null}

          {matchingPreview ? (
            <>
              {(matchingPreview.excludeSharedMemory || matchingPreview.l1Hash.length === 0) ? (
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 8,
                    flexWrap: "wrap",
                  }}
                >
                  {matchingPreview.l1Hash.length === 0 ? (
                    <span
                      data-memory-prompt-estimate=""
                      style={text(12, MUTED, 600)}
                    >
                      {webT("settings.memory.prompt.localEstimate")}
                    </span>
                  ) : <span />}
                  {matchingPreview.excludeSharedMemory ? (
                    <span
                      data-memory-prompt-isolated-badge=""
                      style={text(12, MUTED)}
                    >
                      {webT("settings.memory.prompt.isolatedBadge")}
                    </span>
                  ) : null}
                </div>
              ) : null}

              <div
                data-memory-prompt-slots=""
                style={{
                  borderRadius: "var(--radius-control)",
                  border: "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
                  backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle, #F5F6F8))",
                  overflow: "hidden",
                }}
              >
                {matchingPreview.slots.map((slot, index) => {
                  const pct = slotPercent(slot);
                  const isTaxonomy = slot.slot === "taxonomy" || slot.path === "TAXONOMY.md";
                  const exclusionReason = isTaxonomy
                    ? webT("settings.memory.prompt.taxonomyReason")
                    : promptReason(slot.reason);
                  const activeBot = matchingPreview.botId
                    ? bots.find((b) => b.botId === matchingPreview.botId)
                    : undefined;
                  const botLabel = slot.slot === "bot" ? (activeBot?.name ?? matchingPreview.botId ?? null) : null;
                  return (
                    <div
                      key={`${slot.slot}:${slot.path ?? ""}`}
                      data-memory-prompt-slot={slot.slot}
                      style={{
                        display: "flex",
                        flexDirection: "column",
                        gap: 6,
                        padding: "10px 12px",
                        borderTop: index === 0 ? undefined : `1px solid ${LINE}`,
                      }}
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: 8,
                          flexWrap: "wrap",
                        }}
                      >
                        <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0, flexWrap: "wrap" }}>
                          <span style={text(13, INK, 600)}>{slotDisplayName(slot)}</span>
                          {botLabel ? (
                            <span style={text(12, MUTED)}>· {botLabel}</span>
                          ) : null}
                        </div>
                        {slot.included ? (
                          <span
                            data-memory-slot-usage={slot.slot}
                            style={{
                              ...text(12, MUTED, 600),
                              fontVariantNumeric: "tabular-nums",
                              whiteSpace: "nowrap",
                            }}
                          >
                            {webT("settings.memory.prompt.slotUsage", {
                              used: slot.charsUsed,
                              budget: slot.charsBudget,
                            })}
                          </span>
                        ) : (
                          <span
                            data-memory-slot-excluded={slot.slot}
                            style={{
                              ...text(12, FAINT, 600),
                              whiteSpace: "nowrap",
                            }}
                          >
                            {webT("settings.memory.prompt.excluded")}
                          </span>
                        )}
                      </div>

                      {slot.included && slot.charsBudget > 0 ? (
                        <div
                          aria-hidden="true"
                          style={{
                            height: 5,
                            width: "100%",
                            borderRadius: 999,
                            backgroundColor: "var(--surface-bevel-outer, var(--goat2-surface-muted, #EFF1F5))",
                            overflow: "hidden",
                          }}
                        >
                          <div
                            data-memory-slot-bar={slot.slot}
                            style={{
                              height: "100%",
                              width: `${pct}%`,
                              borderRadius: 999,
                              backgroundColor: slotBarColor(slot, pct),
                            }}
                          />
                        </div>
                      ) : null}

                      {slot.truncatedChars > 0 ? (
                        <div
                          role="status"
                          data-memory-slot-truncated={slot.slot}
                          style={{
                            display: "flex",
                            alignItems: "flex-start",
                            gap: 6,
                            color: "var(--goat2-danger, #B51D2B)",
                            ...text(12, "var(--goat2-danger, #B51D2B)", 500),
                            fontVariantNumeric: "tabular-nums",
                          }}
                        >
                          <AlertTriangleIcon size={13} style={{ marginTop: 1 }} />
                          <span>
                            {webT("settings.memory.prompt.truncatedWarning", {
                              count: slot.truncatedChars,
                            })}
                          </span>
                        </div>
                      ) : null}

                      {!slot.included && exclusionReason ? (
                        <div style={{ ...text(12, MUTED), lineHeight: 1.45 }}>
                          {exclusionReason}
                        </div>
                      ) : null}
                    </div>
                  );
                })}
              </div>

              {(matchingPreview.l1Hash.length > 0 || matchingPreview.slots.some((slot) => Boolean(slot.path))) ? (
                <div
                  style={{
                    display: "flex",
                    flexDirection: "column",
                    gap: 8,
                    paddingTop: 6,
                    borderTop: `1px solid ${LINE}`,
                  }}
                >
                  <button
                    type="button"
                    className="memory-tree-btn"
                    aria-expanded={showMeta}
                    data-memory-prompt-meta-toggle=""
                    onClick={() => setShowMeta((openMeta) => !openMeta)}
                    style={{
                      all: "unset",
                      boxSizing: "border-box",
                      display: "inline-flex",
                      alignItems: "center",
                      gap: 6,
                      padding: "6px 8px",
                      borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                      cursor: "pointer",
                    }}
                  >
                    <Chevron open={showMeta} />
                    <span style={text(12, INK, 500)}>
                      {showMeta
                        ? webT("settings.memory.history.hideMeta")
                        : webT("settings.memory.history.showMeta")}
                    </span>
                  </button>
                  {showMeta ? (
                    <dl
                      data-memory-prompt-meta=""
                      style={{
                        margin: 0,
                        padding: "10px 12px",
                        borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                        border: "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
                        backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle, #F5F6F8))",
                        display: "grid",
                        gridTemplateColumns: "minmax(100px, auto) 1fr",
                        gap: "6px 12px",
                        ...text(12, MUTED),
                      }}
                    >
                      {matchingPreview.l1Hash.length > 0 ? (
                        <>
                          <dt style={text(12, FAINT, 600)}>
                            {webT("settings.memory.prompt.hashLabel")}
                          </dt>
                          <dd style={{ margin: 0 }}>
                            <code
                              data-memory-prompt-hash=""
                              style={{
                                ...text(12, INK, 600),
                                fontFamily: "var(--font-mono, ui-monospace, monospace)",
                                fontVariantNumeric: "tabular-nums",
                                overflowWrap: "anywhere",
                              }}
                            >
                              {matchingPreview.l1Hash}
                            </code>
                          </dd>
                        </>
                      ) : null}
                      {matchingPreview.slots
                        .filter((slot) => Boolean(slot.path))
                        .map((slot) => (
                          <div
                            key={`meta:${slot.slot}:${slot.path ?? ""}`}
                            style={{ display: "contents" }}
                          >
                            <dt style={text(12, FAINT)}>{slotDisplayName(slot)}</dt>
                            <dd style={{ margin: 0 }}>
                              <code
                                data-memory-slot-path={slot.slot}
                                style={{
                                  ...text(12, MUTED),
                                  fontFamily: "var(--font-mono, ui-monospace, monospace)",
                                  overflowWrap: "anywhere",
                                  wordBreak: "normal",
                                }}
                              >
                                {slot.path}
                              </code>
                            </dd>
                          </div>
                        ))}
                    </dl>
                  ) : null}
                </div>
              ) : null}

              <div
                style={{
                  display: "flex",
                  flexDirection: "column",
                  gap: 8,
                  paddingTop: 6,
                  borderTop: `1px solid ${LINE}`,
                }}
              >
                <button
                  type="button"
                  className="memory-tree-btn"
                  aria-expanded={showRaw}
                  data-memory-prompt-raw-toggle=""
                  onClick={() => setShowRaw((openRaw) => !openRaw)}
                  style={{
                    all: "unset",
                    boxSizing: "border-box",
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 6,
                    padding: "6px 8px",
                    borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                    cursor: "pointer",
                  }}
                >
                  <Chevron open={showRaw} />
                  <span style={text(12, INK, 500)}>
                    {webT("settings.memory.prompt.renderedToggle")}
                  </span>
                </button>
                {showRaw ? (
                  <pre
                    data-memory-prompt-raw=""
                    style={{
                      margin: 0,
                      padding: "10px 12px",
                      borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                      border: "1px solid var(--goat2-border, #ECECEC)",
                      backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                      fontFamily: "var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace)",
                      fontSize: 12,
                      lineHeight: "17px",
                      color: INK,
                      overflowX: "auto",
                      whiteSpace: "pre-wrap",
                      overflowWrap: "anywhere",
                    }}
                  >
                    {matchingPreview.rendered}
                  </pre>
                ) : null}
              </div>
            </>
          ) : null}
        </div>
      </div>
    </div>
  );
}
