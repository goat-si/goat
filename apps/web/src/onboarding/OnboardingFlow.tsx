// Linear first-run onboarding flow connecting J1 (Home/Join choice) -> J2 (Peer discovery) -> J3 (SAS verify).
import { useState } from "react";
import { OnboardingHomeChoice } from "./OnboardingHomeChoice.tsx";
import { OnboardingJoinPeer, type DiscoveredPeer } from "./OnboardingJoinPeer.tsx";
import { OnboardingSasVerify } from "./OnboardingSasVerify.tsx";

export type OnboardingFlowStep = "j1" | "j2" | "j3";

export interface OnboardingSasChallenge {
  readonly peerName: string;
  readonly sasCode: string;
}

export interface OnboardingFlowProps {
  readonly initialStep?: OnboardingFlowStep | undefined;
  /** Optional controlled step override. */
  readonly step?: OnboardingFlowStep | undefined;
  readonly onStepChange?: ((step: OnboardingFlowStep) => void) | undefined;
  readonly peers: ReadonlyArray<DiscoveredPeer>;
  readonly scanning?: boolean | undefined;
  readonly connectingPeerId?: string | null | undefined;
  readonly busy?: boolean | undefined;
  readonly sasChallenge?: OnboardingSasChallenge | null | undefined;
  readonly onChooseHome: (residencyEnabled: boolean) => void;
  readonly onConnectPeer: (peer: DiscoveredPeer) => void;
  readonly onRescan?: (() => void) | undefined;
  readonly onSubmitInviteCode?: ((inviteCode: string) => void) | undefined;
  readonly onConfirmSas: () => void;
  readonly onMismatchSas?: (() => void) | undefined;
}

const TOTAL_STEPS = 3;

export function OnboardingFlow({
  initialStep = "j1",
  step: controlledStep,
  onStepChange,
  peers,
  scanning = false,
  connectingPeerId = null,
  busy = false,
  sasChallenge = null,
  onChooseHome,
  onConnectPeer,
  onRescan,
  onSubmitInviteCode,
  onConfirmSas,
  onMismatchSas,
}: OnboardingFlowProps) {
  const [uncontrolledStep, setUncontrolledStep] = useState<OnboardingFlowStep>(initialStep);
  const [selectedPeerName, setSelectedPeerName] = useState<string>("");

  const activeStep = controlledStep ?? uncontrolledStep;

  const setStep = (next: OnboardingFlowStep) => {
    if (controlledStep === undefined) {
      setUncontrolledStep(next);
    }
    onStepChange?.(next);
  };

  if (activeStep === "j1") {
    return (
      <OnboardingHomeChoice
        busy={busy}
        stepCurrent={1}
        stepTotal={TOTAL_STEPS}
        onChooseHome={onChooseHome}
        onChooseJoin={() => setStep("j2")}
      />
    );
  }

  if (activeStep === "j2") {
    return (
      <OnboardingJoinPeer
        peers={peers}
        scanning={scanning}
        connectingPeerId={connectingPeerId}
        stepCurrent={2}
        stepTotal={TOTAL_STEPS}
        onRescan={onRescan}
        onSubmitInviteCode={onSubmitInviteCode}
        onConnectPeer={(peer) => {
          setSelectedPeerName(peer.name);
          onConnectPeer(peer);
          if (sasChallenge !== null) {
            setStep("j3");
          }
        }}
        onBack={() => setStep("j1")}
      />
    );
  }

  const peerName = sasChallenge?.peerName ?? selectedPeerName;
  const sasCode = sasChallenge?.sasCode ?? "";

  return (
    <OnboardingSasVerify
      peerName={peerName}
      sasCode={sasCode}
      busy={busy}
      stepCurrent={3}
      stepTotal={TOTAL_STEPS}
      onConfirm={onConfirmSas}
      onMismatch={() => {
        onMismatchSas?.();
        setStep("j2");
      }}
      onBack={() => setStep("j2")}
    />
  );
}
