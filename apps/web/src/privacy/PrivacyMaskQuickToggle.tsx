// Calm Recessed Precision quick-toggle button for Screen-Share Privacy Mask in the workspace rail footer.
// Uses core i18n keys (settings.general.reading.*) and railFooterButton geometry, zero useEffect, zero side accent stripes.
import { EyeIcon, EyeOffIcon } from "../components/solar";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT } from "../i18n/index.ts";
import { railFooterButton, railFooterIconSize } from "../shell/railFooter.ts";
import { togglePrivacyMask, usePrivacyMaskEnabled } from "./privacyMaskStore.ts";

export function PrivacyMaskQuickToggle() {
  const t = useWebT();
  const enabled = usePrivacyMaskEnabled();
  const label = enabled
    ? t("settings.general.reading.privacyMaskDisableAria")
    : t("settings.general.reading.privacyMaskEnableAria");
  const tooltip = enabled
    ? t("settings.general.reading.privacyMaskTooltipOn")
    : t("settings.general.reading.privacyMaskTooltipOff");

  return (
    <HintTooltip label={tooltip} side="right">
      <button
        type="button"
        data-privacy-mask-toggle="true"
        data-active={enabled ? "true" : "false"}
        aria-label={label}
        aria-pressed={enabled}
        {...railFooterButton}
        style={{
          ...railFooterButton.style,
          display: "inline-flex",
          alignItems: "center",
          justifyContent: "center",
          borderRadius: 8,
          border: "none",
          cursor: "pointer",
          padding: 0,
          backgroundColor: enabled ? "var(--surface-row-selected, rgba(13, 13, 13, 0.08))" : "transparent",
          color: enabled ? "var(--fg-primary, var(--goat2-ink, #0D0D0D))" : "var(--fg-muted, var(--goat2-muted, #5D5D5D))",
        }}
        onClick={() => {
          togglePrivacyMask();
        }}
      >
        {enabled ? (
          <EyeOffIcon
            width={railFooterIconSize}
            height={railFooterIconSize}
            aria-hidden="true"
          />
        ) : (
          <EyeIcon
            width={railFooterIconSize}
            height={railFooterIconSize}
            aria-hidden="true"
          />
        )}
      </button>
    </HintTooltip>
  );
}
