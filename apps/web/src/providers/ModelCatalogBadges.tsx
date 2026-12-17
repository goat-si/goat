// Compact monochrome login-state badge, model capability tags, and extra option controls for the
// model picker and effort popover. Follows DESIGN.md / $dev-design: neutral surfaces, color only
// on the tiny semantic status dot, crisp tabular typography, zero raw hex, zero title attributes.
import {
  resolveCatalogFreshness,
  resolveProviderLoginState,
  summarizeModelCapabilities,
} from "@goat2/client";
import type { ProviderLoginState } from "@goat2/contracts-rs";
import { useRef, type KeyboardEvent } from "react";
import { useWebT, type webT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { isReasoningSelect, selectableProviderOptionChoices } from "./modelTraits.ts";
import { FAINT, INK, MUTED, text } from "./ui.tsx";
import type { ServerProviderEntry, ServerProviderModel } from "./wire.ts";
import type { Selection } from "./defaultSelection.ts";

// Adapted from GOAT 1 TraitsPicker.tsx:834-877 and parity commit 03da6becb52.
export function translateTrait(label: string, t: ReturnType<typeof useWebT>): string {
  const keys: Record<string, Parameters<typeof webT>[0]> = {
    minimal: "modelChip.effort.minimal",
    low: "modelChip.effort.low",
    medium: "modelChip.effort.medium",
    normal: "modelChip.effort.normal",
    high: "modelChip.effort.high",
    xhigh: "modelChip.effort.xhigh",
    "x-high": "modelChip.effort.xhigh",
    "extra high": "modelChip.effort.xhigh",
    standard: "modelChip.effort.standard",
    fast: "modelChip.effort.fast",
    ultrafast: "modelChip.effort.ultrafast",
  };
  const key = keys[label.toLowerCase()];
  return key ? t(key) : label;
}

export interface EffortSegmentStep {
  readonly id: string;
  readonly label: string;
  readonly description?: string | undefined;
}

/**
 * Recessed Precision segmented control for reasoning effort (shared by ModelPicker footer and
 * standalone ComposerEffortLayer). Uses role="radiogroup" + role="radio" with roving tabindex and
 * aria-disabled so keyboard focus stays anchored across pending model changes.
 */
export function EffortSegmentedControl({
  steps,
  selectedIndex,
  ariaLabel,
  disabled = false,
  compact = false,
  activeButtonRef,
  onSelect,
}: {
  readonly steps: ReadonlyArray<EffortSegmentStep>;
  readonly selectedIndex: number;
  readonly ariaLabel: string;
  readonly disabled?: boolean;
  readonly compact?: boolean;
  readonly activeButtonRef?: ((el: HTMLButtonElement | null) => void) | undefined;
  readonly onSelect: (id: string) => void;
}) {
  const t = useWebT();
  const groupRef = useRef<HTMLDivElement>(null);
  const safeIndex = Math.max(0, Math.min(steps.length - 1, selectedIndex));

  const moveFocusAndSelect = (nextIndex: number) => {
    if (disabled) return;
    const clamped = Math.max(0, Math.min(steps.length - 1, nextIndex));
    const step = steps[clamped];
    if (!step) return;
    const radios = groupRef.current?.querySelectorAll<HTMLButtonElement>('[role="radio"]');
    radios?.[clamped]?.focus();
    if (clamped !== safeIndex) {
      onSelect(step.id);
    }
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (isImeComposingEvent(event) || disabled || steps.length === 0) return;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") {
      event.preventDefault();
      event.stopPropagation();
      moveFocusAndSelect(safeIndex + 1);
      return;
    }
    if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
      event.preventDefault();
      event.stopPropagation();
      moveFocusAndSelect(safeIndex - 1);
      return;
    }
    if (event.key === "Home") {
      event.preventDefault();
      event.stopPropagation();
      moveFocusAndSelect(0);
      return;
    }
    if (event.key === "End") {
      event.preventDefault();
      event.stopPropagation();
      moveFocusAndSelect(steps.length - 1);
    }
  };

  return (
    <div
      ref={groupRef}
      role="radiogroup"
      aria-label={ariaLabel}
      aria-disabled={disabled || undefined}
      data-effort-segmented=""
      onKeyDown={handleKeyDown}
      style={{
        alignItems: "center",
        backgroundColor: "var(--surface-bevel-outer, var(--goat2-seg-track))",
        borderRadius: 8,
        boxSizing: "border-box",
        display: "flex",
        gap: 2,
        minWidth: 0,
        opacity: disabled ? 0.64 : 1,
        padding: 3,
        width: compact ? undefined : "100%",
      }}
    >
      {steps.map((step, index) => {
        const active = index === safeIndex;
        const label = translateTrait(step.label, t);
        const { color: _inactiveColor, ...inactiveTextStyle } = text(12, MUTED, 500);
        const btn = (
          <button
            key={step.id}
            ref={active ? activeButtonRef : undefined}
            type="button"
            role="radio"
            aria-checked={active}
            aria-disabled={disabled || undefined}
            aria-label={label}
            tabIndex={active ? 0 : -1}
            data-effort-segment={step.id}
            onClick={() => {
              if (!disabled && !active) onSelect(step.id);
            }}
            style={{
              ...(active ? text(12, INK, 600) : inactiveTextStyle),
              alignItems: "center",
              appearance: "none",
              border: 0,
              borderRadius: 6,
              boxSizing: "border-box",
              cursor: disabled ? "default" : "pointer",
              display: "inline-flex",
              flex: compact ? "0 1 auto" : "1 1 0%",
              height: compact ? 22 : 26,
              justifyContent: "center",
              margin: 0,
              minWidth: 0,
              overflow: "hidden",
              paddingBlock: 0,
              paddingInline: compact ? 7 : 8,
              textAlign: "center",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
              ...(active
                ? {
                    backgroundColor: "var(--surface-row-active, var(--goat2-seg-active))",
                    boxShadow:
                      "0 0 0 1px var(--border-bevel-inner, var(--goat2-border)) inset, 0 1px 2px var(--bevel-contact-shadow)",
                  }
                : {}),
            }}
          >
            <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
              {label}
            </span>
          </button>
        );
        return step.description ? (
          <HintTooltip key={step.id} label={step.description} describe>
            {btn}
          </HintTooltip>
        ) : (
          btn
        );
      })}
    </div>
  );
}

type Descriptor = NonNullable<NonNullable<ServerProviderModel["capabilities"]>["optionDescriptors"]>[number];

const LOGIN_DOT_COLOR: Record<ProviderLoginState, string> = {
  signed_in: "var(--goat2-status-ready)",
  api_key: "var(--goat2-status-ready)",
  logged_out: "var(--goat2-status-info)",
  not_installed: "var(--goat2-status-info)",
  error: "var(--goat2-danger)",
};

/**
 * Quiet inline login-state & catalog freshness indicator beside a provider section heading.
 * Keeps controls neutral; only the 6px status dot carries semantic color.
 */
export function ProviderLoginBadge({ entry }: { entry: ServerProviderEntry }) {
  const t = useWebT();
  const loginState = resolveProviderLoginState(entry);
  const freshness = resolveCatalogFreshness(entry);
  const label =
    entry.probe.auth.planRequired === true
      ? t("providers.loginState.planRequired")
      : loginState === "signed_in"
        ? t("providers.loginState.signedIn")
        : loginState === "api_key"
          ? t("providers.loginState.apiKey")
          : loginState === "logged_out"
            ? t("providers.loginState.loggedOut")
            : loginState === "not_installed"
              ? t("providers.loginState.notInstalled")
              : t("providers.loginState.error");

  return (
    <span
      data-provider-login-badge={loginState}
      style={{
        alignItems: "center",
        display: "inline-flex",
        flexShrink: 0,
        gap: 5,
      }}
    >
      <span
        style={{
          alignItems: "center",
          display: "inline-flex",
          gap: 5,
          ...text(12, MUTED, 500),
          lineHeight: "16px",
          whiteSpace: "nowrap",
        }}
      >
        <span
          aria-hidden="true"
          style={{
            backgroundColor: LOGIN_DOT_COLOR[loginState],
            borderRadius: 99,
            flexShrink: 0,
            height: 6,
            width: 6,
          }}
        />
        {label}
      </span>
      {freshness === "cached" ? (
        <span
          data-catalog-freshness="cached"
          style={{
            ...text(12, FAINT, 500),
            lineHeight: "16px",
            whiteSpace: "nowrap",
          }}
        >
          {t("providers.catalogFreshness.cached")}
        </span>
      ) : null}
    </span>
  );
}

/**
 * Calm borderless capability cues on a model row: uniform 12px tabular-nums context window
 * always visible as plain muted text (zero boxes), plus quiet hover-revealed modality text.
 */
export function ModelCapabilityPills({ model }: { model: ServerProviderModel }) {
  const t = useWebT();
  const caps = summarizeModelCapabilities(model);
  const modalities: Array<{ key: string; label: string }> = [];
  if (caps.hasVideo) {
    modalities.push({ key: "vid", label: t("providers.modelCap.video") });
  } else if (caps.hasImage) {
    modalities.push({ key: "img", label: t("providers.modelCap.image") });
  }
  if (caps.hasPdf) {
    modalities.push({ key: "pdf", label: t("providers.modelCap.pdf") });
  }
  if (!caps.contextLabel && modalities.length === 0) return null;
  const { color: _capColor, ...capTextStyle } = text(12, FAINT);
  const { color: _ctxColor, ...ctxTextStyle } = text(12, FAINT, 500);
  return (
    <span
      data-model-capabilities=""
      style={{
        alignItems: "center",
        display: "inline-flex",
        flexShrink: 0,
        gap: 6,
      }}
    >
      {modalities.length > 0 ? (
        <span
          data-model-cap-modalities=""
          style={{
            alignItems: "center",
            display: "inline-flex",
            gap: 4,
          }}
        >
          {modalities.map((mod) => (
            <span
              key={mod.key}
              data-model-cap={mod.key}
              style={{
                ...capTextStyle,
                fontVariantNumeric: "tabular-nums",
                lineHeight: "16px",
                whiteSpace: "nowrap",
              }}
            >
              {mod.label}
            </span>
          ))}
        </span>
      ) : null}
      {caps.contextLabel ? (
        <span
          data-model-cap="ctx"
          style={{
            ...ctxTextStyle,
            fontVariantNumeric: "tabular-nums",
            lineHeight: "16px",
            whiteSpace: "nowrap",
          }}
        >
          {caps.contextLabel}
        </span>
      ) : null}
    </span>
  );
}

function resolveDescriptorValue(selection: Selection, d: Descriptor): string | boolean | undefined {
  const existing = selection.options?.find((o) => o.id === d.id)?.value;
  if (d.type === "boolean") return typeof existing === "boolean" ? existing : d.currentValue;
  return typeof existing === "string" ? existing : d.currentValue ?? d.options.find((o) => o.isDefault)?.id;
}

function updateOption(selection: Selection, id: string, value: string | boolean): Selection {
  return {
    ...selection,
    options: [...(selection.options ?? []).filter((x) => x.id !== id), { id, value }],
  };
}

/**
 * Extra non-reasoning, non-speed option descriptors rendered inside the compact composer effort
 * popover so Web and Mobile stay symmetric for custom selects and boolean flags.
 */
export function ComposerExtraOptions({
  selection,
  model,
  disabled,
  onPick,
}: {
  selection: Selection;
  model: ServerProviderModel | undefined;
  disabled: boolean;
  onPick: (s: Selection) => void;
}) {
  const descriptors = (model?.capabilities?.optionDescriptors ?? []).filter(
    (d) =>
      !isReasoningSelect(d) &&
      d.id !== "serviceTier" &&
      d.id !== "persistenceMode" &&
      d.id !== "fastMode",
  );
  if (descriptors.length === 0) return null;
  return (
    <>
      {descriptors.map((d) => {
        const value = resolveDescriptorValue(selection, d);
        if (d.type === "boolean") {
          const checked = value === true;
          return (
            <div
              key={d.id}
              data-extra-option={d.id}
              style={{ alignItems: "center", display: "flex", justifyContent: "space-between", gap: 8 }}
            >
              <span style={text(12, MUTED, 500)}>{d.label}</span>
              <button
                type="button"
                role="switch"
                aria-label={d.label}
                aria-checked={checked}
                disabled={disabled}
                onClick={() => onPick(updateOption(selection, d.id, !checked))}
                style={{
                  background: checked ? INK : "var(--goat2-input-border)",
                  border: 0,
                  borderRadius: 99,
                  cursor: disabled ? "default" : "pointer",
                  height: 16,
                  padding: 2,
                  width: 26,
                }}
              >
                <span
                  style={{
                    background: "var(--goat2-popover)",
                    borderRadius: 99,
                    display: "block",
                    height: 12,
                    transform: checked ? "translateX(10px)" : "none",
                    width: 12,
                  }}
                />
              </button>
            </div>
          );
        }
        const choices = selectableProviderOptionChoices(d);
        if (choices.length < 2) return null;
        return (
          <div key={d.id} data-extra-option={d.id}>
            <div style={text(12, MUTED, 500)}>{d.label}</div>
            <div
              role="group"
              aria-label={d.label}
              style={{
                backgroundColor: "var(--surface-bevel-outer, var(--goat2-seg-track))",
                borderRadius: 8,
                display: "flex",
                flexWrap: "wrap",
                gap: 2,
                marginTop: 4,
                padding: 3,
              }}
            >
              {choices.map((choice) => {
                const active = value === choice.id;
                return (
                  <button
                    key={choice.id}
                    type="button"
                    disabled={disabled}
                    aria-pressed={active}
                    onClick={() => onPick(updateOption(selection, d.id, choice.id))}
                    style={{
                      all: "unset",
                      ...text(12, active ? INK : MUTED, active ? 600 : 500),
                      cursor: disabled ? "default" : "pointer",
                      flex: "1 1 auto",
                      padding: "4px 8px",
                      borderRadius: 6,
                      textAlign: "center",
                      whiteSpace: "nowrap",
                      ...(active
                        ? {
                            backgroundColor: "var(--surface-row-active, var(--goat2-seg-active))",
                            boxShadow:
                              "0 0 0 1px var(--border-bevel-inner, var(--goat2-border)) inset, 0 1px 2px var(--bevel-contact-shadow)",
                          }
                        : {}),
                    }}
                  >
                    {choice.label}
                  </button>
                );
              })}
            </div>
          </div>
        );
      })}
    </>
  );
}
