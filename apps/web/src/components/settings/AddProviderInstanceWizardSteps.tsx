import "../../i18n/groups/providerSetup.ts";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { WizardSteps, type WizardStepsText } from "../ui/wizard";
import {
  ADD_PROVIDER_WIZARD_STEPS,
  resolveWizardNavigation,
  type WizardNavigation,
} from "./AddProviderInstanceDialog.logic";

const STEP_LABEL_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  Provider: "providerSetup.provider",
  Identity: "providerSetup.stepIdentity",
  Config: "providerSetup.stepConfig",
  "Set up": "providerSetup.stepSetUp",
};

/** The accessible names of WizardSteps in the interface language. components/ui does not import the catalogs. */
export function useWizardStepsText(): WizardStepsText {
  const t = useWebT();
  return {
    progress: t("providerSetup.wizardProgress"),
    step: (step, number, summary) =>
      summary
        ? t("providerSetup.wizardStepSummary", { step, number, summary })
        : t("providerSetup.wizardStep", { step, number }),
  };
}

interface AddProviderInstanceWizardStepsProps {
  readonly currentStep: number;
  readonly summaries: readonly (string | null)[];
  readonly instanceIdError: string | null;
  readonly steps?: readonly string[];
  readonly identityStep?: number;
  readonly prerequisite?: {
    readonly step: number;
    readonly error: string | null;
  };
  readonly onNavigation: (navigation: WizardNavigation) => void;
  readonly disabled?: boolean;
}

export function AddProviderInstanceWizardSteps({
  currentStep,
  summaries,
  instanceIdError,
  steps = ADD_PROVIDER_WIZARD_STEPS,
  identityStep,
  prerequisite,
  onNavigation,
  disabled = false,
}: AddProviderInstanceWizardStepsProps) {
  const t = useWebT();
  const text = useWizardStepsText();
  return (
    <WizardSteps
      steps={steps.map((step) => (STEP_LABEL_KEYS[step] ? t(STEP_LABEL_KEYS[step]) : step))}
      text={text}
      currentStep={currentStep}
      summaries={summaries}
      isStepDisabled={() => disabled}
      onStepChange={(requestedStep) =>
        onNavigation(
          resolveWizardNavigation(currentStep, requestedStep, steps.length, {
            instanceIdError,
            ...(identityStep === undefined ? {} : { identityStep }),
            ...(prerequisite === undefined ? {} : { prerequisite }),
          }),
        )
      }
    />
  );
}
