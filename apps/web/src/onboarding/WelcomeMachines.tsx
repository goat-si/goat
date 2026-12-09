import { useAddMachine } from "../fleet/useAddMachine.tsx";
import { useWebT } from "../i18n/index.ts";
import { ghostButtonStyle, primaryButtonStyle, secondaryButtonStyle } from "./onboardingStyles.ts";

export function WelcomeMachines({ tailscale, onContinue, onBack }: { readonly tailscale: string; readonly onContinue: () => void; readonly onBack?: (() => void) | undefined }) {
  const t = useWebT();
  const add = useAddMachine();
  return <div data-welcome-step="machines">
    <p className="welcome-bubble">{t(add.available ? "welcome.flow.machines" : "welcome.flow.machinesUnavailable")}</p>
    {tailscale !== "running" ? <p>{t(add.available ? "welcome.flow.tailscaleOffAdd" : "welcome.flow.tailscaleOffContinue")}</p> : null}
    <div className="welcome-actions">
      {onBack ? <button type="button" style={ghostButtonStyle} onClick={onBack}>{t("onboarding.action.back")}</button> : null}
      {add.available ? <button type="button" style={primaryButtonStyle} onClick={add.open}>{t("welcome.flow.addMachine")}</button> : null}
      <button type="button" style={secondaryButtonStyle} onClick={onContinue}>{t(add.available ? "welcome.flow.justThis" : "welcome.flow.continue")}</button>
    </div>
    {add.dialog}
  </div>;
}
