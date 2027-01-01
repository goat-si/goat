import type { PhoneMachineCheck } from "@goat2/client";
import { useWebT } from "../i18n/index.ts";
import {
  dockCardStyle,
  dockHeadingStyle,
  formatSasCode,
  headerStackStyle,
  sasCodeTextStyle,
  sasPlateStyle,
  secondaryButtonStyle,
  subtitleStyle,
} from "../onboarding/onboardingStyles.ts";

export interface MachineCheckCardProps {
  readonly check: PhoneMachineCheck;
  readonly onClose: () => void;
}

export function MachineCheckCard({ check, onClose }: MachineCheckCardProps) {
  const t = useWebT();
  return (
    <div
      data-machine-check=""
      style={{ position: "fixed", insetInline: 0, top: 72, zIndex: 906, display: "flex", justifyContent: "center", pointerEvents: "none" }}
    >
      <section role="status" aria-label={t("secret.machineCheck.title")} style={{ ...dockCardStyle, maxWidth: 380, pointerEvents: "auto" }}>
        <div style={headerStackStyle}>
          <h2 style={dockHeadingStyle}>{t("secret.machineCheck.title")}</h2>
          <p style={subtitleStyle}>{t("secret.machineCheck.body", { phone: check.phoneName })}</p>
        </div>
        <div style={sasPlateStyle}>
          <span data-machine-check-code="" style={sasCodeTextStyle}>
            {formatSasCode(check.code)}
          </span>
        </div>
        <button type="button" onClick={onClose} style={secondaryButtonStyle}>
          {t("secret.machineCheck.close")}
        </button>
      </section>
    </div>
  );
}
