// Compact monochrome login-state badge and model capability tags for the model picker, and the trait
// label translations the composer controls share. Follows DESIGN.md / $dev-design: neutral surfaces, color only
// on the tiny semantic status dot, crisp tabular typography, zero raw hex, zero title attributes.
import {
  resolveCatalogFreshness,
  resolveProviderLoginState,
  summarizeModelCapabilities,
} from "@goat2/client";
import type { ProviderLoginState } from "@goat2/contracts-rs";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT, type webT } from "../i18n/index.ts";
import { FAINT, MUTED, text } from "./ui.tsx";
import type { ServerProviderEntry, ServerProviderModel } from "./wire.ts";

// Adapted from GOAT 1 TraitsPicker.tsx:834-877 and parity commit 03da6becb52.
export function translateTrait(label: string, t: ReturnType<typeof useWebT>): string {
  const keys: Record<string, Parameters<typeof webT>[0]> = {
    none: "modelChip.off",
    minimal: "modelChip.effort.minimal",
    low: "modelChip.effort.low",
    medium: "modelChip.effort.medium",
    normal: "modelChip.effort.normal",
    high: "modelChip.effort.high",
    xhigh: "modelChip.effort.xhigh",
    "x-high": "modelChip.effort.xhigh",
    "extra high": "modelChip.effort.xhigh",
    max: "modelChip.effort.max",
    ultra: "modelChip.effort.ultra",
    ultrabrowse: "modelChip.effort.ultrabrowse",
    standard: "modelChip.effort.standard",
    fast: "modelChip.effort.fast",
    ultrafast: "modelChip.effort.ultrafast",
  };
  const key = keys[label.toLowerCase()];
  return key ? t(key) : label;
}

const LOGIN_DOT_COLOR: Record<ProviderLoginState, string> = {
  signed_in: "var(--goat2-status-ready)",
  api_key: "var(--goat2-status-ready)",
  logged_out: "var(--signal-needs)",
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
 * Calm borderless capability cues on a model row: uniform 12px tabular-nums context window and
 * lifecycle warning always visible as plain text (zero boxes), plus hover-revealed modality and
 * capability details.
 */
export function ModelCapabilityPills({ model }: { model: ServerProviderModel }) {
  const t = useWebT();
  const caps = summarizeModelCapabilities(model);
  const details: Array<{ key: string; label: string }> = [];
  if (caps.hasImage) details.push({ key: "img", label: t("providers.modelCap.image") });
  if (caps.hasVideo) details.push({ key: "vid", label: t("providers.modelCap.video") });
  if (caps.hasAudio) details.push({ key: "aud", label: t("providers.modelCap.audio") });
  if (caps.hasPdf) details.push({ key: "pdf", label: t("providers.modelCap.pdf") });
  if (caps.hasReasoning) details.push({ key: "reasoning", label: t("providers.modelCap.reasoning") });
  if (caps.hasFast) details.push({ key: "fast", label: t("providers.modelCap.fast") });
  if (caps.hasWebSearch) details.push({ key: "web", label: t("providers.modelCap.webSearch") });
  if (caps.hasMultiAgent) details.push({ key: "multi-agent", label: t("providers.modelCap.multiAgent") });
  if (caps.maxOutputLabel) {
    details.push({ key: "out", label: t("providers.modelCap.maxOutput", { tokens: caps.maxOutputLabel }) });
  }
  const hasLifecycle = caps.isRetiring || caps.upgradeTargetSlug !== null;
  if (!caps.contextLabel && details.length === 0 && !hasLifecycle) return null;
  const { color: _capColor, ...capTextStyle } = text(12, FAINT);
  const { color: _ctxColor, ...ctxTextStyle } = text(12, FAINT, 500);
  const lifecycleHint = caps.isRetiring
    ? caps.upgradeTargetSlug
      ? t("providers.modelCap.retiringUpgradeHint", { target: caps.upgradeTargetSlug })
      : t("providers.modelCap.retiringHint")
    : caps.upgradeTargetSlug
      ? t("providers.modelCap.upgradeHint", { target: caps.upgradeTargetSlug })
      : undefined;
  const contextHint =
    caps.contextLabel && caps.maxOutputLabel
      ? t("providers.modelCap.contextAndOutputHint", {
          context: caps.contextLabel,
          output: caps.maxOutputLabel,
        })
      : undefined;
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
      {details.length > 0 ? (
        <span
          data-model-cap-modalities=""
          style={{
            alignItems: "center",
            display: "inline-flex",
            gap: 4,
          }}
        >
          {details.map((item) => (
            <span
              key={item.key}
              data-model-cap={item.key}
              style={{
                ...capTextStyle,
                fontVariantNumeric: "tabular-nums",
                lineHeight: "16px",
                whiteSpace: "nowrap",
              }}
            >
              {item.label}
            </span>
          ))}
        </span>
      ) : null}
      {hasLifecycle ? (
        <HintTooltip label={lifecycleHint} describe>
          <span
            data-model-cap={caps.isRetiring ? "retiring" : "upgrade"}
            data-upgrade-target={caps.upgradeTargetSlug ?? undefined}
            style={{
              ...text(12, caps.isRetiring ? "var(--signal-needs)" : FAINT, 500),
              fontVariantNumeric: "tabular-nums",
              lineHeight: "16px",
              whiteSpace: "nowrap",
            }}
          >
            {caps.isRetiring ? t("providers.modelCap.retiring") : t("providers.modelCap.upgrade")}
          </span>
        </HintTooltip>
      ) : null}
      {caps.contextLabel ? (
        <HintTooltip label={contextHint} describe>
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
        </HintTooltip>
      ) : null}
    </span>
  );
}
