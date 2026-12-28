// Compact monochrome login-state badge and model capability tags for the model picker, and the trait
// label translations the composer controls share. Follows DESIGN.md / $dev-design: neutral surfaces, color only
// on the tiny semantic status dot, crisp tabular typography, zero raw hex, zero title attributes.
import {
  resolveCatalogFreshness,
  resolveProviderLoginState,
  summarizeModelCapabilities,
} from "@goat2/client";
import type { ProviderLoginState } from "@goat2/contracts-rs";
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
