// Compact monochrome login-state badge, model capability tags, and extra option controls for the
// model picker and effort popover. Follows DESIGN.md / $dev-design: neutral surfaces, color only
// on the tiny semantic status dot, crisp tabular typography, zero raw hex, zero title attributes.
import {
  resolveCatalogFreshness,
  resolveProviderLoginState,
  summarizeModelCapabilities,
} from "@goat2/client";
import type { ProviderLoginState } from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index.ts";
import { isReasoningSelect, selectableProviderOptionChoices } from "./modelTraits.ts";
import { FAINT, INK, LINE, MUTED, text } from "./ui.tsx";
import type { ServerProviderEntry, ServerProviderModel } from "./wire.ts";
import type { Selection } from "./defaultSelection.ts";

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
          backgroundColor: "var(--goat2-surface-muted)",
          borderRadius: 99,
          boxShadow: `0 0 0 1px ${LINE} inset`,
          display: "inline-flex",
          gap: 4,
          height: 18,
          paddingInline: 6,
          ...text(11, MUTED, 500),
          lineHeight: "14px",
          whiteSpace: "nowrap",
        }}
      >
        <span
          aria-hidden="true"
          style={{
            backgroundColor: LOGIN_DOT_COLOR[loginState],
            borderRadius: 99,
            flexShrink: 0,
            height: 5,
            width: 5,
          }}
        />
        {label}
      </span>
      {freshness === "cached" ? (
        <span
          data-catalog-freshness="cached"
          style={{
            ...text(11, FAINT, 500),
            lineHeight: "14px",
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
 * Monochrome typographic capability tags on a model row (context window + multimodal inputs).
 * Shows at most context window + compact modality cues so row scannability stays calm.
 */
export function ModelCapabilityPills({ model }: { model: ServerProviderModel }) {
  const t = useWebT();
  const caps = summarizeModelCapabilities(model);
  const pills: Array<{ key: string; label: string }> = [];
  if (caps.contextLabel) {
    pills.push({ key: "ctx", label: caps.contextLabel });
  }
  if (caps.hasVideo) {
    pills.push({ key: "vid", label: t("providers.modelCap.video") });
  } else if (caps.hasImage) {
    pills.push({ key: "img", label: t("providers.modelCap.image") });
  }
  if (caps.hasPdf) {
    pills.push({ key: "pdf", label: t("providers.modelCap.pdf") });
  }
  if (pills.length === 0) return null;
  return (
    <span
      data-model-capabilities=""
      style={{
        alignItems: "center",
        display: "inline-flex",
        flexShrink: 0,
        gap: 3,
      }}
    >
      {pills.map((pill) => (
        <span
          key={pill.key}
          data-model-cap={pill.key}
          style={{
            ...text(11, FAINT, 500),
            backgroundColor: "var(--goat2-surface-muted)",
            borderRadius: 4,
            fontVariantNumeric: "tabular-nums",
            lineHeight: "14px",
            padding: "1px 4px",
            whiteSpace: "nowrap",
          }}
        >
          {pill.label}
        </span>
      ))}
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
                backgroundColor: "var(--goat2-surface-muted)",
                borderRadius: 8,
                display: "flex",
                flexWrap: "wrap",
                gap: 2,
                marginTop: 4,
                padding: 2,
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
                      ...text(12, active ? INK : MUTED, active ? 500 : undefined),
                      cursor: disabled ? "default" : "pointer",
                      flex: "1 1 auto",
                      padding: "4px 6px",
                      borderRadius: 6,
                      textAlign: "center",
                      whiteSpace: "nowrap",
                      ...(active
                        ? {
                            backgroundColor: "var(--goat2-popover)",
                            boxShadow: "var(--goat2-shadow-effort-thumb)",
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
