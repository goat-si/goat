import { classifyOnboardingError, type OnboardingDiagnosticStage } from "@goat2/client";
import { useSafeGT } from "../../i18n/safeGT";
import { Notice } from "./Notice";
import { OnboardingDiagnosticsBanner } from "./OnboardingDiagnosticsBanner";

export function ErrorBanner(props: {
  readonly message: string;
  readonly stage?: OnboardingDiagnosticStage;
  readonly onRetry?: () => void;
}) {
  const gt = useSafeGT();
  if (props.stage || classifyOnboardingError(props.message).code !== "unknown") {
    return (
      <OnboardingDiagnosticsBanner
        error={props.message}
        stage={props.stage ?? "connection"}
        onRetry={props.onRetry}
      />
    );
  }
  return (
    <Notice
      tone="danger"
      message={props.message}
      actionLabel={props.onRetry ? gt("Try again") : undefined}
      onAction={props.onRetry}
    />
  );
}
