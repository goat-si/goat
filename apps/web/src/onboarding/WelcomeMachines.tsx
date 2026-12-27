import { useState } from "react";
import { useAddMachine } from "../fleet/useAddMachine.tsx";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { CODE_JOIN_DISMISSED_KEY } from "./codeJoinEligibility.ts";
import { WelcomeHubOffer } from "./WelcomeHubOffer.tsx";
import { ghostButtonStyle, primaryButtonStyle, secondaryButtonStyle } from "./onboardingStyles.ts";

export function WelcomeMachines({
  tailscale,
  machines = 1,
  onContinue,
  onBack,
  onJoined,
}: {
  readonly tailscale: string;
  readonly machines?: number;
  readonly onContinue: () => void;
  readonly onBack?: (() => void) | undefined;
  /** A machine joined while this step was open. */
  readonly onJoined?: (() => void) | undefined;
}) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const [justJoined, setJustJoined] = useState(false);
  const add = useAddMachine({
    allowDispatch: false,
    onJoined: () => {
      setJustJoined(true);
      onJoined?.();
    },
  });
  const connectedCount = justJoined ? Math.max(machines, 2) : machines;
  const hasMultipleMachines = connectedCount > 1;

  const chooseJustThis = () => {
    // Choosing "Just this computer" in Welcome suppresses CodeJoinGate from immediately ambushing the user (P1-2).
    if (!hasMultipleMachines) {
      try {
        globalThis.localStorage?.setItem(CODE_JOIN_DISMISSED_KEY, "1");
      } catch {
        // Private mode: continue cleanly.
      }
    }
    onContinue();
  };

  return (
    <div data-welcome-step="machines">
      <p className="welcome-bubble">
        {hasMultipleMachines
          ? t("welcome.flow.machinesConnected", { count: String(connectedCount) })
          : t(add.available ? "welcome.flow.machines" : "welcome.flow.machinesUnavailable")}
      </p>
      {!hasMultipleMachines && tailscale !== "running" ? (
        <p>{t(add.available ? "welcome.flow.tailscaleOffAdd" : "welcome.flow.tailscaleOffContinue")}</p>
      ) : null}
      {hasMultipleMachines && client !== null ? <WelcomeHubOffer client={client} /> : null}
      <div className="welcome-actions">
        {onBack ? (
          <button type="button" style={ghostButtonStyle} onClick={onBack}>
            {t("onboarding.action.back")}
          </button>
        ) : null}
        {hasMultipleMachines ? (
          <>
            {add.available ? (
              <button type="button" style={secondaryButtonStyle} onClick={add.open}>
                {t("welcome.flow.addAnotherMachine")}
              </button>
            ) : null}
            <button type="button" style={primaryButtonStyle} onClick={onContinue}>
              {t("welcome.flow.continue")}
            </button>
          </>
        ) : (
          <>
            {add.available ? (
              <button type="button" style={primaryButtonStyle} onClick={add.open}>
                {t("welcome.flow.addMachine")}
              </button>
            ) : null}
            <button type="button" style={secondaryButtonStyle} onClick={chooseJustThis}>
              {t(add.available ? "welcome.flow.justThis" : "welcome.flow.continue")}
            </button>
          </>
        )}
      </div>
      {add.dialog}
    </div>
  );
}
