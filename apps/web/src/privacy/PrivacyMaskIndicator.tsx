// Rail footer indicator for the screen-share privacy mask. It renders nothing while the mask is off (PHIL-02, Default
// Is Silent). The mask survives a restart, so while it is on the rail says so and opens the setting. A click never
// turns the mask off by itself: that could reveal text in the middle of a screen share.
import { EyeOffIcon } from "../components/solar";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT } from "../i18n/index.ts";
import { railFooterButton, railFooterIconSize } from "../shell/railFooter.ts";
import { V1Boundary } from "../V1Boundary.tsx";
import { isCssHighlightSupported } from "./privacyMaskController.ts";
import { usePrivacyMaskEnabled } from "./privacyMaskStore.ts";

export function PrivacyMaskIndicator({ onOpenSetting }: { readonly onOpenSetting: () => void }) {
  const t = useWebT();
  const enabled = usePrivacyMaskEnabled();
  // Return before the boundary: an empty boundary element would still take a gap in the rail footer.
  if (!enabled || !isCssHighlightSupported()) return null;
  const label = t("settings.general.reading.privacyMaskIndicator");
  return (
    <V1Boundary>
      <HintTooltip label={label} side="right">
        <button
          type="button"
          data-privacy-mask-indicator=""
          aria-label={label}
          {...railFooterButton}
          className="flex shrink-0 cursor-pointer items-center justify-center rounded-lg text-[var(--goat2-muted)]"
          onClick={onOpenSetting}
        >
          <EyeOffIcon size={railFooterIconSize} aria-hidden />
        </button>
      </HintTooltip>
    </V1Boundary>
  );
}
