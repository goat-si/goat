// Prominent top-of-Memory-tab Dreaming model & execution bar reusing GOAT's exact ModelChip.
import type { MachineRef, ModelSelection } from "@goat2/contracts-rs";
import type { MemoryDreamModelConfig, MemoryStatusDetail } from "../../host/memory.ts";
import { useWebT } from "../../i18n/index.ts";
import { observeVisibleAnimation } from "../../lib/visibleAnimation.ts";
import { ModelChip } from "../../providers/ModelChip.tsx";
import { RemoteProvidersScope } from "../../providers/RemoteProvidersScope.tsx";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../components/ui/tooltip.tsx";
import { FAINT, INK, MUTED, text } from "../../providers/ui.tsx";

export interface MemoryDreamingBarProps {
  readonly detail: MemoryStatusDetail;
  readonly remoteMachine?: MachineRef | null;
  readonly disabled: boolean;
  readonly dreaming: boolean;
  readonly dreamNotice: string | null;
  readonly dreamError?: string | null | undefined;
  readonly onUpdateDreamModel: (next: MemoryDreamModelConfig) => void;
  readonly onDreamNow: () => void;
  readonly onCancelDream: () => void;
}

function parseResolvedSelection(resolvedModel: string | null): ModelSelection | null {
  if (!resolvedModel) return null;
  const slash = resolvedModel.indexOf("/");
  if (slash <= 0 || slash >= resolvedModel.length - 1) return null;
  return {
    instanceId: resolvedModel.slice(0, slash),
    model: resolvedModel.slice(slash + 1),
  };
}

function toDreamModelSelection(value: {
  readonly instanceId: string;
  readonly model: string;
  readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
}): ModelSelection {
  return {
    instanceId: value.instanceId,
    model: value.model,
    ...(value.options && value.options.length > 0
      ? { options: value.options.map((opt) => ({ id: opt.id, value: opt.value })) }
      : {}),
  };
}

export function isNonBenignDreamFallback(reason: string | null | undefined): reason is string {
  if (!reason) return false;
  return (
    reason !== "policy_deterministic_only" &&
    reason !== "deterministic_only_selected" &&
    reason !== "pressure_dream_tier0_only" &&
    reason !== "no_clean_episodic_signal"
  );
}

export function formatDreamFallbackReason(
  reason: string,
  webT: ReturnType<typeof useWebT>,
): string {
  switch (reason) {
    case "policy_deterministic_only":
    case "deterministic_only_selected":
      return webT("settings.memory.dreamBar.fallbackDeterministicOnly");
    case "no_authenticated_ready_provider":
      return webT("settings.memory.dreamBar.fallbackNoReadyProvider");
    case "no_agentic_sandbox_provider":
      return webT("settings.memory.dreamBar.fallbackNoSandboxProvider");
    case "no_authorized_memory_egress_provider":
    case "pinned_provider_egress_not_authorized":
      return webT("settings.memory.dreamBar.fallbackNoProviderConsent");
    case "no_eligible_model_in_provider_pool":
      return webT("settings.memory.dreamBar.fallbackNoEligibleModel");
    case "pinned_provider_unavailable":
    case "pinned_provider_not_ready_or_unauthenticated":
      return webT("settings.memory.dreamBar.fallbackPinnedProviderOffline");
    case "pinned_provider_lacks_agentic_sandbox":
      return webT("settings.memory.dreamBar.fallbackPinnedProviderUnsupported");
    case "pinned_model_unavailable":
      return webT("settings.memory.dreamBar.fallbackPinnedModelUnavailable");
    case "agentic_timeout":
      return webT("settings.memory.dreamBar.fallbackAgenticTimeout");
    case "no_clean_episodic_signal":
      return webT("settings.memory.dreamBar.fallbackNoCleanSignal");
    case "policy_violation:semantic_output_schema_mismatch":
      return webT("settings.memory.dreamBar.fallbackSchemaMismatch");
    default:
      if (reason.startsWith("model_failure:")) {
        return webT("settings.memory.dreamBar.fallbackModelFailure");
      }
      if (reason.startsWith("policy_violation:")) {
        return webT("settings.memory.dreamBar.fallbackPolicyViolation");
      }
      return reason.replaceAll("_", " ");
  }
}

function formatActiveDreamStage(
  stage: string | null,
  resolvedDisplay: string | null,
  isDeterministicOnly: boolean,
  webT: ReturnType<typeof useWebT>,
): string {
  const normalized = stage?.trim().toLowerCase() ?? "";
  switch (normalized) {
    case "collect":
      return webT("settings.memory.dreamBar.stageCollect");
    case "consolidate":
      return !isDeterministicOnly && resolvedDisplay
        ? webT("settings.memory.dreamBar.stageConsolidateWithModel", { model: resolvedDisplay })
        : webT("settings.memory.dreamBar.stageConsolidate");
    case "gate":
      return webT("settings.memory.dreamBar.stageGate");
    case "commit":
      return webT("settings.memory.dreamBar.stageCommit");
    default:
      return webT("settings.memory.dreamBar.stageStarting");
  }
}

function SpinnerGlyph() {
  return (
    <svg
      ref={observeVisibleAnimation}
      className="memory-dream-spinner"
      width="12"
      height="12"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      aria-hidden="true"
    >
      <circle cx="12" cy="12" r="9" opacity="0.22" />
      <path d="M21 12a9 9 0 0 0-9-9" />
    </svg>
  );
}

export function MemoryDreamingBar({
  detail,
  remoteMachine = null,
  disabled,
  dreaming,
  dreamNotice,
  dreamError = null,
  onUpdateDreamModel,
  onDreamNow,
  onCancelDream,
}: MemoryDreamingBarProps) {
  const webT = useWebT();
  const mode = detail.dreamModel.mode;
  const isAgentic = detail.dreamResolvedMode === "agentic";
  const isDeterministicOnly = mode === "deterministic_only";
  const isRunning = dreaming || detail.dreamStage !== null;

  const chipSelection: ModelSelection | null =
    mode === "pinned" && detail.dreamModel.selection
      ? detail.dreamModel.selection
      : mode === "auto"
        ? parseResolvedSelection(detail.dreamResolvedModel)
        : null;

  const resolvedDisplay =
    mode === "pinned" && detail.dreamModel.selection
      ? `${detail.dreamModel.selection.instanceId}/${detail.dreamModel.selection.model}`
      : detail.dreamResolvedModel;

  const lastRunFailed = detail.dreamLastRunTier === "failed";
  const hasNonBenignFallback = isNonBenignDreamFallback(detail.dreamFallbackReason);
  const lastRunFellBack =
    !isDeterministicOnly &&
    ((detail.dreamLastRunTier === "deterministic" && hasNonBenignFallback) ||
      (!isAgentic && hasNonBenignFallback));

  const badgeState: "running" | "failed" | "fallback" | "agentic" | "deterministic" = isRunning
    ? "running"
    : lastRunFailed
      ? "failed"
      : lastRunFellBack
        ? "fallback"
        : isAgentic
          ? "agentic"
          : "deterministic";

  const activeStageLabel = isRunning
    ? formatActiveDreamStage(detail.dreamStage, resolvedDisplay, isDeterministicOnly, webT)
    : null;

  const dotColor =
    badgeState === "agentic"
      ? "var(--goat2-status-ready, #1F9D55)"
      : badgeState === "failed"
        ? "var(--goat2-danger, #D83A3A)"
        : badgeState === "fallback"
          ? "var(--goat2-status-warn, #C27A0E)"
          : MUTED;

  const modeBadgeLabel =
    badgeState === "running"
      ? webT("settings.memory.config.dreamRunning")
      : badgeState === "failed"
        ? webT("settings.memory.dreamBar.modeFailed")
        : badgeState === "fallback"
          ? webT("settings.memory.dreamBar.modeFallback")
          : badgeState === "agentic"
            ? webT("settings.memory.dreamBar.modeAgentic")
            : webT("settings.memory.dreamBar.modeDeterministic");

  const statusLine = isDeterministicOnly
    ? webT("settings.memory.dreamBar.deterministicSummary")
    : mode === "pinned" && resolvedDisplay
      ? webT("settings.memory.dreamBar.pinnedSummary", { model: resolvedDisplay })
      : resolvedDisplay
        ? webT("settings.memory.dreamBar.autoResolvedSummary", { model: resolvedDisplay })
        : webT("settings.memory.dreamBar.autoFallbackSummary", {
            reason: formatDreamFallbackReason(
              detail.dreamFallbackReason ?? "no_authenticated_ready_provider",
              webT,
            ),
          });

  const lastRunTierLabel =
    detail.dreamLastRunTier === "agentic"
      ? webT("settings.memory.dreamBar.modeAgentic")
      : detail.dreamLastRunTier === "failed"
        ? webT("settings.memory.dreamBar.modeFailed")
        : webT("settings.memory.dreamBar.modeDeterministic");

  const lastRunLabel =
    detail.dreamLastRunTier && detail.dreamLastRunModel
      ? webT("settings.memory.dreamBar.lastRunWithModel", {
          tier: lastRunTierLabel,
          model: detail.dreamLastRunModel,
        })
      : detail.dreamLastRunTier
        ? webT("settings.memory.dreamBar.lastRunTierOnly", {
            tier: lastRunTierLabel,
          })
        : null;

  const pickerNode = (
    <ModelChip
      label={webT("settings.memory.dreamBar.modelPickerAria")}
      variant="field"
      popupAlign="end"
      disabled={disabled || !detail.hasV2Fields}
      selection={chipSelection}
      onChange={(next) =>
        onUpdateDreamModel({
          mode: "pinned",
          selection: toDreamModelSelection(next),
        })
      }
    />
  );

  return (
    <section
      aria-label={webT("settings.memory.dreamBar.aria")}
      data-memory-dream-bar=""
      data-memory-dream-mode={mode}
      data-memory-dream-resolved-mode={detail.dreamResolvedMode ?? "deterministic"}
      data-memory-dream-badge-state={badgeState}
      style={{
        backgroundColor: "var(--goat2-surface, #FFFFFF)",
        border: "1px solid var(--goat2-border, #ECECEC)",
        borderRadius: 12,
        padding: "12px 16px",
        display: "flex",
        flexDirection: "column",
        gap: 10,
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 12,
          flexWrap: "wrap",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0, flex: "1 1 260px" }}>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <span style={text(13, INK, 600)}>{webT("settings.memory.dreamBar.title")}</span>
            <span
              data-memory-dream-mode-badge=""
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 5,
                padding: "2px 8px",
                borderRadius: 999,
                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                border: "1px solid var(--goat2-border, #E5E5E5)",
                ...text(12, INK, 500),
                whiteSpace: "nowrap",
              }}
            >
              {badgeState === "running" ? (
                <SpinnerGlyph />
              ) : (
                <span
                  aria-hidden="true"
                  style={{
                    width: 6,
                    height: 6,
                    borderRadius: "50%",
                    backgroundColor: dotColor,
                    flexShrink: 0,
                  }}
                />
              )}
              {modeBadgeLabel}
            </span>
          </div>

          <Tooltip>
            <TooltipTrigger
              render={
                <div
                  data-memory-dream-bar-status=""
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 6,
                    flexWrap: "wrap",
                    ...text(12, MUTED),
                    fontVariantNumeric: "tabular-nums",
                  }}
                />
              }
            >
              <span>{statusLine}</span>
              {hasNonBenignFallback && !isDeterministicOnly && resolvedDisplay && detail.dreamFallbackReason ? (
                <>
                  <span aria-hidden="true" style={text(12, FAINT)}>·</span>
                  <span
                    data-memory-dream-fallback-reason=""
                    style={text(
                      12,
                      lastRunFailed
                        ? "var(--goat2-danger, #D83A3A)"
                        : "var(--goat2-status-warn, #C27A0E)",
                      500,
                    )}
                  >
                    {formatDreamFallbackReason(detail.dreamFallbackReason, webT)}
                  </span>
                </>
              ) : null}
              {lastRunLabel ? (
                <>
                  <span aria-hidden="true" style={text(12, FAINT)}>·</span>
                  <span data-memory-dream-last-run="">{lastRunLabel}</span>
                </>
              ) : null}
              {detail.dreamLastRunSummary ? (
                <>
                  <span aria-hidden="true" style={text(12, FAINT)}>·</span>
                  <span>{detail.dreamLastRunSummary}</span>
                </>
              ) : null}
            </TooltipTrigger>
            <TooltipPopup side="bottom">{webT("settings.memory.dreamBar.autoChainTooltip")}</TooltipPopup>
          </Tooltip>
        </div>

        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 8,
            flexWrap: "wrap",
            flexShrink: 0,
          }}
        >
          <div
            role="radiogroup"
            aria-label={webT("settings.memory.dreamBar.routingModeAria")}
            data-memory-dream-routing=""
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 2,
              padding: 2,
              borderRadius: 9,
              backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              border: "1px solid var(--goat2-border, #ECECEC)",
              flexShrink: 0,
            }}
          >
            <button
              type="button"
              role="radio"
              aria-checked={mode === "auto"}
              disabled={disabled || !detail.hasV2Fields}
              data-memory-dream-mode-option="auto"
              onClick={() => {
                if (mode !== "auto") onUpdateDreamModel({ mode: "auto" });
              }}
              style={{
                all: "unset",
                boxSizing: "border-box",
                cursor: disabled || !detail.hasV2Fields ? "default" : "pointer",
                opacity: disabled || !detail.hasV2Fields ? 0.55 : 1,
                height: 24,
                paddingInline: 9,
                borderRadius: 7,
                display: "inline-flex",
                alignItems: "center",
                backgroundColor: mode === "auto" ? "var(--goat2-surface, #FFFFFF)" : "transparent",
                boxShadow:
                  mode === "auto"
                    ? "var(--goat2-border-strong, #DFDFDF) 0px 0px 0px 1px inset"
                    : undefined,
                ...text(12, mode === "auto" ? INK : MUTED, mode === "auto" ? 600 : 500),
                whiteSpace: "nowrap",
              }}
            >
              {webT("settings.memory.dreamBar.autoOption")}
            </button>
            <button
              type="button"
              role="radio"
              aria-checked={isDeterministicOnly}
              disabled={disabled || !detail.hasV2Fields}
              data-memory-dream-mode-option="deterministic_only"
              onClick={() => {
                if (!isDeterministicOnly) onUpdateDreamModel({ mode: "deterministic_only" });
              }}
              style={{
                all: "unset",
                boxSizing: "border-box",
                cursor: disabled || !detail.hasV2Fields ? "default" : "pointer",
                opacity: disabled || !detail.hasV2Fields ? 0.55 : 1,
                height: 24,
                paddingInline: 9,
                borderRadius: 7,
                display: "inline-flex",
                alignItems: "center",
                backgroundColor: isDeterministicOnly ? "var(--goat2-surface, #FFFFFF)" : "transparent",
                boxShadow: isDeterministicOnly
                  ? "var(--goat2-border-strong, #DFDFDF) 0px 0px 0px 1px inset"
                  : undefined,
                ...text(12, isDeterministicOnly ? INK : MUTED, isDeterministicOnly ? 600 : 500),
                whiteSpace: "nowrap",
              }}
            >
              {webT("settings.memory.dreamBar.deterministicOption")}
            </button>
          </div>

          <div data-memory-dream-model-picker="" style={{ display: "inline-flex", alignItems: "center" }}>
            {remoteMachine ? (
              <RemoteProvidersScope machine={remoteMachine}>{pickerNode}</RemoteProvidersScope>
            ) : (
              pickerNode
            )}
          </div>

          <button
            type="button"
            disabled={isRunning || disabled || !detail.hasV2Fields}
            data-memory-dream-bar-run=""
            onClick={onDreamNow}
            style={{
              all: "unset",
              boxSizing: "border-box",
              display: "inline-flex",
              alignItems: "center",
              justifyContent: "center",
              gap: 6,
              height: 28,
              paddingInline: 12,
              borderRadius: 8,
              cursor: isRunning || disabled || !detail.hasV2Fields ? "default" : "pointer",
              opacity: isRunning || disabled || !detail.hasV2Fields ? 0.5 : 1,
              backgroundColor: "var(--goat2-surface, #FFFFFF)",
              boxShadow: "var(--goat2-border-strong, #DFDFDF) 0px 0px 0px 1px inset",
              ...text(12, INK, 500),
              whiteSpace: "nowrap",
            }}
          >
            {isRunning ? <SpinnerGlyph /> : null}
            {isRunning
              ? webT("settings.memory.config.dreamRunning")
              : webT("settings.memory.config.dreamNow")}
          </button>

          {isRunning ? (
            <button
              type="button"
              disabled={disabled}
              data-memory-dream-bar-cancel=""
              onClick={onCancelDream}
              style={{
                all: "unset",
                boxSizing: "border-box",
                display: "inline-flex",
                alignItems: "center",
                justifyContent: "center",
                height: 28,
                paddingInline: 10,
                borderRadius: 8,
                cursor: disabled ? "default" : "pointer",
                opacity: disabled ? 0.5 : 1,
                backgroundColor: "var(--goat2-surface, #FFFFFF)",
                boxShadow: "var(--goat2-border-strong, #DFDFDF) 0px 0px 0px 1px inset",
                ...text(12, MUTED, 500),
                whiteSpace: "nowrap",
              }}
            >
              {webT("settings.memory.config.dreamCancel")}
            </button>
          ) : null}
        </div>
      </div>

      {activeStageLabel ? (
        <div
          role="status"
          aria-live="polite"
          data-memory-dream-live-progress=""
          data-memory-dream-stage={detail.dreamStage ?? "starting"}
          style={{
            display: "flex",
            alignItems: "center",
            gap: 8,
            padding: "7px 10px",
            borderRadius: 8,
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            border: "1px solid var(--goat2-border, #ECECEC)",
            ...text(12, INK, 500),
          }}
        >
          <SpinnerGlyph />
          <span>{activeStageLabel}</span>
        </div>
      ) : null}

      {dreamError ? (
        <div
          role="alert"
          data-memory-dream-bar-error=""
          style={{
            padding: "7px 10px",
            borderRadius: 8,
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            border: "1px solid var(--goat2-danger, #D83A3A)",
            ...text(12, "var(--goat2-danger, #D83A3A)", 500),
          }}
        >
          {dreamError}
        </div>
      ) : null}

      {dreamNotice ? (
        <div role="status" data-memory-dream-bar-notice="" style={text(12, MUTED)}>
          {dreamNotice}
        </div>
      ) : null}
    </section>
  );
}
