import type { CSSProperties, ReactNode } from "react";
import type {
  MemoryDreamStage,
  MemoryEpisodicRetention,
  MemorySemanticActionKind,
  MemoryStatusDetail,
  MemoryStatusSnapshot,
} from "../../host/memory.ts";
import { HostErrorText } from "../../i18n/HostErrorText";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { MemoryDreamProviderConsent } from "./MemoryDreamProviderConsent.tsx";
import { displayBotPurpose } from "../../bot-home/copy.ts";
import { FAINT, INK, LINE, MUTED, Toggle, text } from "../../providers/ui.tsx";
import { MemoryStorageMeter } from "./MemoryStorageMeter.tsx";
import { MemorySyncPanel } from "./MemorySyncPanel.tsx";
import {
  DREAM_STAGE_ORDER,
  describeSemanticStatus,
  formatRelativeMemoryTime,
} from "./memoryViewModel.ts";

const VECTOR_BUILD_OUTCOMES: Record<string, WebTranslationKey> = {
  building: "settings.memory.config.vectorBuilding", committed: "settings.memory.config.vectorCompleted",
  failed: "settings.memory.config.vectorFailed", cancelled: "settings.memory.config.vectorCancelled",
  superseded: "settings.memory.config.vectorSuperseded", up_to_date: "settings.memory.config.vectorUpToDate",
};
const VECTOR_BUILD_REASONS: Record<string, WebTranslationKey> = {
  version_bump: "settings.memory.config.vectorVersion", missing_or_invalid_index: "settings.memory.config.vectorMissing",
  changed_files: "settings.memory.config.vectorChanged", provider_changed: "settings.memory.config.vectorProvider",
  requested: "settings.memory.config.vectorRequested",
};

export interface MemoryConfigureBotItem {
  readonly botId: string;
  readonly name: string;
  readonly purpose?: string | undefined;
  readonly role?: string | undefined;
  readonly excludeSharedMemory: boolean;
}

export interface MemoryConfigureTabProps {
  readonly status: MemoryStatusSnapshot;
  readonly detail: MemoryStatusDetail;
  readonly bots: readonly MemoryConfigureBotItem[];
  readonly nowMs?: number | undefined;
  readonly disconnected?: boolean | undefined;
  readonly savingSettings: boolean;
  readonly dreaming: boolean;
  readonly dreamNotice: string | null;
  readonly semanticBusy: boolean;
  readonly semanticNotice: string | null;
  readonly togglingBotId: string | null;
  readonly syncToggleSaving: boolean;
  readonly syncing: boolean;
  readonly compacting: boolean;
  readonly rebuildingIndex: boolean;
  readonly syncNotice: string | null;
  readonly compactMessage: string | null;
  readonly actionError: string | null;
  readonly onUpdateSettings: (patch: {
    readonly memoryEnabled?: boolean;
    readonly memoryEpisodicRetention?: MemoryEpisodicRetention;
    readonly memoryDreamEnabled?: boolean;
    readonly memoryDreamRequireL1Approval?: boolean;
    readonly memorySemanticEnabled?: boolean;
  }) => void;
  readonly onDreamNow: () => void;
  readonly onCancelDream: () => void;
  readonly onSemanticAction: (action: MemorySemanticActionKind) => void;
  readonly onToggleBotExcludeShared: (botId: string, next: boolean) => void;
  readonly onPreviewBotPrompt: (botId: string) => void;
  readonly onToggleSync: (next: boolean) => void;
  readonly onSyncNow: () => void;
  readonly onCompact: () => void;
  readonly onRebuildIndex: () => void;
  readonly onOpenConflicts: () => void;
  readonly canEnablePeerSync?: ((nodeId: string) => boolean) | undefined;
  readonly enablingPeerNodeId?: string | null | undefined;
  readonly onEnablePeerSync?: ((nodeId: string) => void) | undefined;
}

const RETENTION_OPTIONS: ReadonlyArray<{
  readonly value: MemoryEpisodicRetention;
  readonly labelKey: WebTranslationKey;
}> = [
  { value: "never", labelKey: "settings.memory.config.retentionNever" },
  { value: "30d", labelKey: "settings.memory.config.retention30d" },
  { value: "90d", labelKey: "settings.memory.config.retention90d" },
];

const DREAM_STAGE_LABEL_KEYS: Readonly<Record<MemoryDreamStage, WebTranslationKey>> = {
  collect: "settings.memory.config.dreamStage.collect",
  consolidate: "settings.memory.config.dreamStage.consolidate",
  gate: "settings.memory.config.dreamStage.gate",
  commit: "settings.memory.config.dreamStage.commit",
};

const ROW_DIVIDER_STYLE: CSSProperties = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  gap: 16,
  borderTop: `1px solid ${LINE}`,
  paddingTop: 12,
};

const SECTION_BODY_STYLE: CSSProperties = {
  display: "flex",
  flexDirection: "column",
  gap: 10,
  borderTop: `1px solid ${LINE}`,
  paddingTop: 12,
};

function CheckGlyph() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M20 6 9 17l-5-5" />
    </svg>
  );
}

function EyeGlyph() {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0" />
      <circle cx="12" cy="12" r="3" />
    </svg>
  );
}

function ConfigActionButton({
  children,
  onClick,
  disabled = false,
  dataAttrs,
}: {
  readonly children: ReactNode;
  readonly onClick: () => void;
  readonly disabled?: boolean | undefined;
  readonly dataAttrs?: Readonly<Record<string, string>> | undefined;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      {...dataAttrs}
      style={{
        all: "unset", boxSizing: "border-box", display: "inline-flex", alignItems: "center", gap: 6,
        height: 28, paddingInline: 12, borderRadius: 8, cursor: disabled ? "default" : "pointer",
        opacity: disabled ? 0.5 : 1, flexShrink: 0, color: INK, backgroundColor: "var(--goat2-surface, #FFFFFF)",
        boxShadow: "var(--goat2-border-strong, #DFDFDF) 0px 0px 0px 1px inset",
        ...text(13, INK, 500), whiteSpace: "nowrap",
      }}
    >
      {children}
    </button>
  );
}

function ConfigCard({
  ariaLabel,
  dataAttr,
  children,
}: {
  readonly ariaLabel: string;
  readonly dataAttr: string;
  readonly children: ReactNode;
}) {
  return (
    <section
      aria-label={ariaLabel}
      {...{ [dataAttr]: "" }}
      style={{
        backgroundColor: "var(--goat2-surface, #FFFFFF)",
        border: "1px solid var(--goat2-border, #ECECEC)",
        borderRadius: 12,
        padding: "16px 18px",
        display: "flex",
        flexDirection: "column",
        gap: 14,
      }}
    >
      {children}
    </section>
  );
}

function semanticToneColor(tone: "ok" | "warn" | "danger" | "muted"): string {
  switch (tone) {
    case "ok": return "var(--goat2-status-ready, #1F9D55)";
    case "warn": return "var(--goat2-status-warn, #C27A0E)";
    case "danger": return "var(--goat2-danger, #D83A3A)";
    default: return MUTED;
  }
}

function resolveActiveDreamStageIndex(stage: string | null, dreaming: boolean): number {
  if (stage !== null) {
    const normalized = stage.trim().toLowerCase();
    const index = DREAM_STAGE_ORDER.findIndex((item) => item === normalized);
    if (index >= 0) return index;
  }
  return dreaming ? 0 : -1;
}

export function MemoryConfigureTab({
  status,
  detail,
  bots,
  nowMs,
  disconnected = false,
  savingSettings,
  dreaming,
  dreamNotice,
  semanticBusy,
  semanticNotice,
  togglingBotId,
  syncToggleSaving,
  syncing,
  compacting,
  rebuildingIndex,
  syncNotice,
  compactMessage,
  actionError,
  onUpdateSettings,
  onDreamNow,
  onCancelDream,
  onSemanticAction,
  onToggleBotExcludeShared,
  onPreviewBotPrompt,
  onToggleSync,
  onSyncNow,
  onCompact,
  onRebuildIndex,
  onOpenConflicts,
  canEnablePeerSync,
  enablingPeerNodeId = null,
  onEnablePeerSync,
}: MemoryConfigureTabProps) {
  const webT = useWebT();
  const controlsDisabled = savingSettings || disconnected;
  const v2ControlsDisabled = controlsDisabled || !detail.hasV2Fields;
  const isOffHome = Boolean(detail.dreamLeaderDevice && detail.dreamLeaderDevice !== status.deviceId);
  const leaderName = detail.dreamLeaderDevice ?? status.deviceId;
  const activeDreamIndex = resolveActiveDreamStageIndex(detail.dreamStage, dreaming);
  const showDreamCancel = dreaming || detail.dreamStage !== null;
  const semanticDesc = describeSemanticStatus(detail.semantic);
  const showSemanticDownload = semanticDesc.canDownload || detail.semantic.state === "error";
  const semanticProgress =
    detail.semantic.state === "downloading" && detail.semantic.downloadPercent !== undefined
      ? Math.max(0, Math.min(100, Math.round(detail.semantic.downloadPercent)))
      : null;

  return (
    <div data-memory-configure-tab="" style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      <ConfigCard ariaLabel={webT("settings.memory.config.retentionTitle")} dataAttr="data-memory-config-retention">
        <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
          <h2 style={{ ...text(15, INK, 600), margin: 0, textWrap: "balance" }}>{webT("settings.memory.config.retentionTitle")}</h2>
          <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}>{webT("settings.memory.config.retentionSubtitle")}</p>
        </div>

        <div style={ROW_DIVIDER_STYLE}>
          <span style={text(13, INK, 500)}>{webT("settings.memory.useInConversations")}</span>
          <Toggle
            label={webT("settings.memory.useInConversations")}
            on={status.enabled}
            disabled={controlsDisabled}
            onChange={(next) => onUpdateSettings({ memoryEnabled: next })}
          />
        </div>

        <div style={{ ...ROW_DIVIDER_STYLE, flexWrap: "wrap" }}>
          <span style={text(13, INK, 500)}>{webT("settings.memory.config.dailyRetentionLabel")}</span>
          <div
            role="radiogroup"
            aria-label={webT("settings.memory.config.dailyRetentionLabel")}
            style={{ display: "inline-flex", alignItems: "center", gap: 2, padding: 3, borderRadius: 9, backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", border: "1px solid var(--goat2-border, #ECECEC)" }}
          >
            {RETENTION_OPTIONS.map((option) => {
              const selected = detail.episodicRetention === option.value;
              return (
                <button
                  key={option.value}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  tabIndex={selected ? 0 : -1}
                  data-memory-retention-option={option.value}
                  disabled={v2ControlsDisabled}
                  onClick={() => onUpdateSettings({ memoryEpisodicRetention: option.value })}
                  onKeyDown={(event) => {
                    const direction = event.key === "ArrowRight" || event.key === "ArrowDown" ? 1 : event.key === "ArrowLeft" || event.key === "ArrowUp" ? -1 : 0;
                    if (!direction) return;
                    event.preventDefault();
                    const index = RETENTION_OPTIONS.findIndex((item) => item.value === option.value);
                    const next = RETENTION_OPTIONS[(index + direction + RETENTION_OPTIONS.length) % RETENTION_OPTIONS.length];
                    if (next) {
                      onUpdateSettings({ memoryEpisodicRetention: next.value });
                      event.currentTarget.parentElement?.querySelector<HTMLButtonElement>(`[data-memory-retention-option="${next.value}"]`)?.focus();
                    }
                  }}
                  style={{
                    all: "unset", boxSizing: "border-box", cursor: v2ControlsDisabled ? "default" : "pointer",
                    opacity: v2ControlsDisabled ? 0.6 : 1, height: 24, paddingInline: 10, borderRadius: 7,
                    display: "inline-flex", alignItems: "center",
                    backgroundColor: selected ? "var(--goat2-surface, #FFFFFF)" : "transparent",
                    boxShadow: selected ? "var(--goat2-border-strong, #DFDFDF) 0px 0px 0px 1px inset" : undefined,
                    ...text(12, selected ? INK : MUTED, selected ? 600 : 500),
                    fontVariantNumeric: "tabular-nums", whiteSpace: "nowrap",
                  }}
                >
                  {webT(option.labelKey)}
                </button>
              );
            })}
          </div>
        </div>

        <div style={ROW_DIVIDER_STYLE}>
          <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0 }}>
            <span style={text(13, INK, 500)}>{webT("settings.memory.config.l1ApprovalLabel")}</span>
            <span style={{ ...text(12, MUTED), maxWidth: "65ch" }}>{webT("settings.memory.config.l1ApprovalHint")}</span>
          </div>
          <Toggle
            label={webT("settings.memory.config.l1ApprovalLabel")}
            on={detail.dreamRequireL1Approval}
            disabled={v2ControlsDisabled}
            onChange={(next) => onUpdateSettings({ memoryDreamRequireL1Approval: next })}
          />
        </div>
      </ConfigCard>

      <ConfigCard ariaLabel={webT("settings.memory.config.dreamTitle")} dataAttr="data-memory-config-dream">
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 16 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0 }}>
            <h2 style={{ ...text(15, INK, 600), margin: 0, textWrap: "balance" }}>{webT("settings.memory.config.dreamTitle")}</h2>
            <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}>{webT("settings.memory.config.dreamSubtitle")}</p>
          </div>
          <Toggle
            label={webT("settings.memory.config.dreamAutoLabel")}
            on={detail.dreamEnabled}
            disabled={v2ControlsDisabled}
            onChange={(next) => onUpdateSettings({ memoryDreamEnabled: next })}
          />
        </div>

        <div style={SECTION_BODY_STYLE}>
          {isOffHome ? (
            <div role="status" data-memory-dream-off-home="" style={{ backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)", border: "1px solid var(--goat2-border, #ECECEC)", borderRadius: 8, padding: "8px 10px", ...text(12, MUTED, 500) }}>
              {webT("settings.memory.config.dreamOffHome", { device: leaderName })}
            </div>
          ) : null}

          <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap", ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>
            {!isOffHome ? (
              <>
                <span>{webT("settings.memory.config.dreamLeader", { device: leaderName })}</span>
                <span aria-hidden="true" style={text(12, FAINT)}>·</span>
              </>
            ) : null}
            <span>{webT("settings.memory.config.dreamLastRun", { time: formatRelativeMemoryTime(detail.dreamLastRunAt, nowMs) })}</span>
            <span aria-hidden="true" style={text(12, FAINT)}>·</span>
            <span>{webT("settings.memory.config.dreamPending", { count: detail.dreamPendingSessions })}</span>
          </div>

          {detail.hasV2Fields ? <MemoryDreamProviderConsent disabled={controlsDisabled} /> : null}

          <div data-memory-dream-stages="" style={{ display: "grid", gridTemplateColumns: "repeat(4, minmax(0, 1fr))", gap: 8 }}>
            {DREAM_STAGE_ORDER.map((stage, index) => {
              const isActive = activeDreamIndex === index;
              const isCompleted = activeDreamIndex > index;
              return (
                <div
                  key={stage}
                  data-memory-dream-stage={stage}
                  data-memory-dream-stage-active={isActive ? "true" : "false"}
                  aria-current={isActive ? "step" : undefined}
                  style={{
                    display: "flex", alignItems: "center", justifyContent: "center", gap: 6,
                    padding: "7px 10px", borderRadius: 8,
                    backgroundColor: isActive ? "var(--goat2-surface-muted, #F3F3F3)" : "var(--goat2-surface-subtle, #FAFAFA)",
                    border: isActive ? "1px solid var(--goat2-border-strong, #DFDFDF)" : "1px solid var(--goat2-border, #ECECEC)",
                    ...text(12, isActive || isCompleted ? INK : MUTED, isActive ? 600 : 500),
                    whiteSpace: "nowrap",
                  }}
                >
                  {isCompleted ? <CheckGlyph /> : null}
                  <span>{webT(DREAM_STAGE_LABEL_KEYS[stage])}</span>
                </div>
              );
            })}
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <ConfigActionButton disabled={dreaming || disconnected || !detail.hasV2Fields} onClick={onDreamNow} dataAttrs={{ "data-memory-dream-now": "" }}>
              {dreaming ? webT("settings.memory.config.dreamRunning") : webT("settings.memory.config.dreamNow")}
            </ConfigActionButton>
            {showDreamCancel ? (
              <ConfigActionButton disabled={disconnected} onClick={onCancelDream} dataAttrs={{ "data-memory-dream-cancel": "" }}>
                {webT("settings.memory.config.dreamCancel")}
              </ConfigActionButton>
            ) : null}
          </div>

          {dreamNotice ? (
            <div role="status" data-memory-dream-notice="" style={text(12, MUTED)}>{dreamNotice}</div>
          ) : null}
        </div>
      </ConfigCard>

      <ConfigCard ariaLabel={webT("settings.memory.config.semanticTitle")} dataAttr="data-memory-config-semantic">
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 16 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0 }}>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <h2 style={{ ...text(15, INK, 600), margin: 0, textWrap: "balance" }}>{webT("settings.memory.config.semanticTitle")}</h2>
            </div>
            <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}>{webT("settings.memory.config.semanticSubtitle")}</p>
          </div>
          <Toggle
            label={webT("settings.memory.config.semanticToggle")}
            on={detail.semantic.enabled}
            disabled={v2ControlsDisabled}
            onChange={(next) => onUpdateSettings({ memorySemanticEnabled: next })}
          />
        </div>

        <div style={SECTION_BODY_STYLE}>
          <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap", fontVariantNumeric: "tabular-nums" }}>
            <span
              data-memory-semantic-state={detail.semantic.state}
              style={{
                display: "inline-flex", alignItems: "center", gap: 6,
                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", border: "1px solid var(--goat2-border, #ECECEC)",
                borderRadius: 999, padding: "2px 9px", ...text(12, INK, 600),
                fontVariantNumeric: "tabular-nums", whiteSpace: "nowrap",
              }}
            >
              <span aria-hidden="true" style={{ width: 6, height: 6, borderRadius: 999, backgroundColor: semanticToneColor(semanticDesc.tone), flexShrink: 0 }} />
              {semanticDesc.label}
            </span>
            <span style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>{semanticDesc.detail}</span>
            <span aria-hidden="true" style={text(12, FAINT)}>·</span>
            <span style={{ ...text(12, FAINT), fontVariantNumeric: "tabular-nums" }}>
              {webT("settings.memory.config.semanticChunks", { count: detail.semantic.indexedChunks })}
            </span>
            <span aria-hidden="true" style={text(12, FAINT)}>·</span>
            <span data-memory-last-built="" style={text(12, FAINT)}>{webT("settings.memory.config.lastBuilt", { time: detail.semantic.lastBuiltAt ? formatRelativeMemoryTime(detail.semantic.lastBuiltAt, nowMs) : webT("settings.memory.time.unknown") })}</span>
          </div>

          {detail.semantic.vectorBuild ? (
            <div role="status" data-memory-vector-build="" style={text(12, MUTED)}>
              {webT("settings.memory.config.vectorBuild", {
                outcome: webT(VECTOR_BUILD_OUTCOMES[detail.semantic.vectorBuild.outcome] ?? "settings.memory.config.vectorOther"),
                reason: webT(VECTOR_BUILD_REASONS[detail.semantic.vectorBuild.reason] ?? "settings.memory.config.vectorOther"),
                provider: detail.semantic.vectorBuild.provider,
                items: detail.semantic.vectorBuild.items,
                chunks: detail.semantic.vectorBuild.chunks,
              })}
              {detail.semantic.vectorBuild.durationMs !== undefined
                ? webT("settings.memory.config.vectorBuildDuration", { duration: detail.semantic.vectorBuild.durationMs })
                : ""}
              {detail.semantic.vectorBuild.error ? ` · ${detail.semantic.vectorBuild.error}` : ""}
            </div>
          ) : null}

          {semanticProgress !== null ? (
            <div
              role="progressbar"
              aria-label={semanticDesc.label}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={semanticProgress}
              data-memory-semantic-progress=""
              style={{ width: "100%", height: 7, borderRadius: 999, backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", overflow: "hidden" }}
            >
              <div style={{ width: `${semanticProgress}%`, height: "100%", borderRadius: 999, backgroundColor: "var(--goat2-ink, #0D0D0D)", transition: "width 160ms ease" }} />
            </div>
          ) : null}

          {detail.semantic.error ? (
            <div role="alert" data-memory-semantic-error="" style={{ backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)", border: "1px solid var(--goat2-danger, #D83A3A)", borderRadius: 8, padding: "8px 10px", ...text(12, "var(--goat2-danger-text, var(--goat2-danger, #B42318))", 500) }}>
              <HostErrorText message={detail.semantic.error} />
            </div>
          ) : null}

          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            {showSemanticDownload ? (
              <ConfigActionButton disabled={semanticBusy || disconnected || !detail.hasV2Fields} onClick={() => onSemanticAction("download")} dataAttrs={{ "data-memory-semantic-download": "" }}>
                {detail.semantic.state === "error" ? webT("settings.memory.config.semanticRetry") : webT("settings.memory.config.semanticDownload")}
              </ConfigActionButton>
            ) : null}
            <ConfigActionButton disabled={rebuildingIndex || status.indexState === "building" || disconnected} onClick={onRebuildIndex} dataAttrs={{ "data-memory-rebuild-index": "" }}>
              {rebuildingIndex || status.indexState === "building" ? webT("settings.memory.config.semanticRebuilding") : webT("settings.memory.config.semanticRebuild")}
            </ConfigActionButton>
          </div>

          {semanticNotice ? (
            <div role="status" data-memory-semantic-notice="" style={text(12, MUTED)}>{semanticNotice}</div>
          ) : null}
        </div>
      </ConfigCard>

      <MemorySyncPanel
        status={status}
        nowMs={nowMs}
        disconnected={disconnected}
        toggleSaving={syncToggleSaving}
        syncing={syncing}
        syncNotice={syncNotice}
        actionError={actionError}
        onToggleSync={onToggleSync}
        onSyncNow={onSyncNow}
        onOpenConflicts={onOpenConflicts}
        canEnablePeerSync={canEnablePeerSync}
        enablingPeerNodeId={enablingPeerNodeId}
        onEnablePeerSync={onEnablePeerSync}
      />

      <ConfigCard ariaLabel={webT("settings.memory.config.botsTitle")} dataAttr="data-memory-config-bots">
        <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
          <h2 style={{ ...text(15, INK, 600), margin: 0, textWrap: "balance" }}>{webT("settings.memory.config.botsTitle")}</h2>
          <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}>{webT("settings.memory.config.botsSubtitle")}</p>
        </div>

        {bots.length === 0 ? (
          <div data-memory-bots-empty="" style={{ borderTop: `1px solid ${LINE}`, paddingTop: 12, ...text(12, MUTED) }}>
            {webT("settings.memory.config.botsEmpty")}
          </div>
        ) : (
          <div style={{ display: "flex", flexDirection: "column" }}>
            {bots.map((bot) => {
              const botBusy = togglingBotId === bot.botId || disconnected || !detail.hasV2Fields;
              return (
                <div key={bot.botId} data-memory-bot-row={bot.botId} style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 14, flexWrap: "wrap", borderTop: `1px solid ${LINE}`, paddingBlock: 12 }}>
                  <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0, flex: "1 1 200px" }}>
                    <span style={text(13, INK, 500)}>{bot.name}</span>
                    {bot.purpose ? <span style={{ ...text(12, MUTED), maxWidth: "65ch" }}>{displayBotPurpose({ purpose: bot.purpose, role: bot.role }, webT)}</span> : null}
                  </div>
                  <div style={{ display: "flex", alignItems: "center", gap: 14, flexWrap: "wrap", flexShrink: 0 }}>
                    <div style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
                      <span style={text(12, MUTED)}>{webT("settings.memory.config.botExcludeShared")}</span>
                      <Toggle
                        label={`${webT("settings.memory.config.botExcludeShared")} (${bot.name})`}
                        on={bot.excludeSharedMemory}
                        disabled={botBusy}
                        onChange={(next) => onToggleBotExcludeShared(bot.botId, next)}
                      />
                    </div>
                    <ConfigActionButton disabled={disconnected} onClick={() => onPreviewBotPrompt(bot.botId)} dataAttrs={{ "data-memory-bot-preview": bot.botId }}>
                      <EyeGlyph />
                      <span>{webT("settings.memory.config.botPreviewPrompt")}</span>
                    </ConfigActionButton>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </ConfigCard>

      <MemoryStorageMeter
        status={status}
        compacting={compacting}
        disconnected={disconnected}
        compactMessage={compactMessage}
        onCompact={onCompact}
      />
    </div>
  );
}
