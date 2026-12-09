import { classifyOnboardingError, type OnboardingDiagnosticStage } from "@goat2/client";
import { Notice } from "./Notice";
import { OnboardingDiagnosticsBanner } from "./OnboardingDiagnosticsBanner";

export function ErrorBanner(props: {
  readonly message: string;
  readonly stage?: OnboardingDiagnosticStage;
  readonly onRetry?: () => void;
}) {
  if (props.stage || classifyOnboardingError(props.message).code !== "unknown") {
    return (
      <OnboardingDiagnosticsBanner
        error={props.message}
        stage={props.stage ?? "connection"}
        onRetry={props.onRetry}
      />
    );
  }
  return <Notice tone="danger" message={props.message} />;
}
